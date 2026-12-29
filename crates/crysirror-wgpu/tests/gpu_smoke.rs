// SPDX-License-Identifier: MPL-2.0
use crysirror_core::service::InputFrame;
use crysirror_runtime::Runtime;
use crysirror_wgpu::{Gpu, Renderer, RenderingPath};
use std::{path::Path, sync::Arc};

#[test]
#[ignore = "requires a real wgpu adapter or Mesa software Vulkan"]
fn shared_scene_reaches_actual_pixels() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/desktop/project.json");
    let state = tempfile::tempdir().unwrap();
    let mut rt = Runtime::load(&root, state.path()).unwrap();
    rt.tick(0, InputFrame::default()).unwrap();
    let instance = wgpu::Instance::default();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&instance, None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    renderer.set_scene3d(rt.project.scene3d.as_ref()).unwrap();
    let pixels = renderer
        .capture(
            &rt.host.scene,
            &mut rt.assets,
            rt.project.canvas,
            rt.project.background,
        )
        .unwrap();
    assert_eq!(pixels.dimensions(), (960, 540));
    let left = pixels.get_pixel(35, 35).0;
    let right = pixels.get_pixel(700, 35).0;
    assert!(
        left[1] > left[0],
        "left client must show its green asset: {left:?}"
    );
    assert!(
        right[0] > right[1],
        "right client must show its orange asset: {right:?}"
    );
    assert_ne!(
        pixels.get_pixel(480, 270).0,
        rt.project.background,
        "3D scene must affect center pixels"
    );
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn siglus_resource_uses_shared_upload_and_compute_rays_keep_overlays() {
    let state = tempfile::tempdir().unwrap();
    std::fs::create_dir(state.path().join("assets")).unwrap();
    let mut g00 = vec![0, 1, 0, 1, 0];
    g00.extend(0u32.to_le_bytes());
    g00.extend(4u32.to_le_bytes());
    g00.extend([1, 10, 200, 20]);
    std::fs::write(state.path().join("assets/panel.g00"), g00).unwrap();
    let mut project: serde_json::Value =
        serde_json::from_str(include_str!("../../../examples/desktop/arena.json")).unwrap();
    project["canvas"] = serde_json::json!([320, 180]);
    project["clients"][0]["program"] = serde_json::json!([
        {"op":"sprite","id":0,"asset":"panel.g00","rect":[0,0,24,24],"z":1}, {"op":"halt"}
    ]);
    let anchor = state.path().join("project.json");
    std::fs::write(&anchor, serde_json::to_vec(&project).unwrap()).unwrap();
    let mut rt = Runtime::load(&anchor, &state.path().join("state")).unwrap();
    rt.project.background = [16, 20, 30, 128];
    rt.assets
        .decoders
        .register("g00", Arc::new(crysirror_siglus::SiglusImageDecoder))
        .unwrap();
    rt.tick(0, InputFrame::default()).unwrap();
    let instance = wgpu::Instance::default();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&instance, None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    renderer.set_scene3d(rt.project.scene3d.as_ref()).unwrap();
    renderer
        .set_rendering_path(RenderingPath::ComputeRaytrace)
        .unwrap();
    assert!(renderer
        .set_rendering_path(RenderingPath::HardwareRaytrace)
        .is_err());
    let pixels = renderer
        .capture(
            &rt.host.scene,
            &mut rt.assets,
            rt.project.canvas,
            rt.project.background,
        )
        .unwrap();
    let green = pixels.get_pixel(12, 12).0;
    let background = pixels.get_pixel(319, 179).0;
    for (actual, expected) in background.into_iter().zip(rt.project.background) {
        assert!(
            actual.abs_diff(expected) <= 1,
            "ray background must preserve sRGB and alpha: {background:?}"
        );
    }
    assert!(
        green[1] > 180 && green[0] < 30 && green[2] < 30,
        "native resource channels: {green:?}"
    );
    assert_ne!(
        pixels.get_pixel(160, 110).0,
        rt.project.background,
        "ray traversal must hit 3D geometry"
    );
    assert!(
        pixels.pixels().any(|p| p[0] > 30 && p[1] > 40 && p[2] > 50),
        "3D shaded pixels expected"
    );
    renderer.set_rendering_path(RenderingPath::Raster).unwrap();
    let raster = renderer
        .capture(
            &rt.host.scene,
            &mut rt.assets,
            rt.project.canvas,
            rt.project.background,
        )
        .unwrap();
    assert_eq!(
        pixels.get_pixel(12, 12),
        raster.get_pixel(12, 12),
        "native overlay must survive renderer changes"
    );
    assert_ne!(
        pixels.as_raw(),
        raster.as_raw(),
        "compute shading/shadow path must execute independently"
    );
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn retained_layers_blend_and_clip_match_linear_color_equations() {
    use crysirror_core::state::ClientId;
    use crysirror_scene::{
        layer::{LayerSpec, LayerSystem},
        world::WorldCommand,
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/desktop/systems.json");
    let state = tempfile::tempdir().unwrap();
    let mut rt = Runtime::load(&root, state.path()).unwrap();
    rt.tick(0, InputFrame::default()).unwrap();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    let modes = ["normal", "add", "subtract", "multiply", "screen"];
    let layers:Vec<LayerSpec>=modes.iter().enumerate().map(|(i,mode)|serde_json::from_value(serde_json::json!({"id":i,"rect":[i*24,0,20,20],"paint":{"kind":"solid","color":[100,160,200,128]},"blend":mode,"clip":[0,0,10,20]})).unwrap()).collect();
    let mut system = LayerSystem::default();
    system.install(ClientId(1), &layers).unwrap();
    renderer
        .set_engine_frame(system.frame([128, 32]).unwrap())
        .unwrap();
    let bg = [80, 100, 120, 255];
    let image = renderer
        .capture(&rt.host.scene, &mut rt.assets, [128, 32], bg)
        .unwrap();
    let linear = crysirror_wgpu::geometry::linear;
    let encode = |v: f32| {
        let v = v.clamp(0., 1.);
        ((if v <= 0.0031308 {
            v * 12.92
        } else {
            1.055 * v.powf(1. / 2.4) - 0.055
        }) * 255.)
            .round() as u8
    };
    for (i, mode) in modes.iter().enumerate() {
        let actual = image.get_pixel(i as u32 * 24 + 5, 5).0;
        for ch in 0..3 {
            let src = linear([100, 160, 200][ch]);
            let dst = linear(bg[ch]);
            let a = 128. / 255.;
            let expected = encode(match *mode {
                "normal" => src * a + dst * (1. - a),
                "add" => src * a + dst,
                "subtract" => dst - src * a,
                "multiply" => dst * src * a + dst * (1. - a),
                "screen" => src * a + dst * (1. - src * a),
                _ => unreachable!(),
            });
            assert!(
                actual[ch].abs_diff(expected) <= 2,
                "{mode} channel {ch}: actual {actual:?}, expected {expected}"
            );
        }
        assert_eq!(
            image.get_pixel(i as u32 * 24 + 15, 5).0,
            bg,
            "scissor must exclude the right half of {mode}"
        );
    }
    // Dynamic world extraction reaches both actual renderer paths; motion changes pixels.
    for path in [RenderingPath::Raster, RenderingPath::ComputeRaytrace] {
        renderer.set_rendering_path(path).unwrap();
        renderer
            .set_engine_frame(rt.host.engine.frame(rt.project.canvas).unwrap())
            .unwrap();
        renderer
            .set_scene3d(rt.render_scene3d().unwrap().as_ref())
            .unwrap();
        let a = renderer
            .capture(
                &rt.host.scene,
                &mut rt.assets,
                rt.project.canvas,
                rt.project.background,
            )
            .unwrap();
        rt.host
            .engine
            .world
            .apply_batch(
                ClientId(1),
                &[WorldCommand::SetVisible {
                    id: 1,
                    visible: false,
                }],
            )
            .unwrap();
        renderer
            .set_scene3d(rt.render_scene3d().unwrap().as_ref())
            .unwrap();
        let b = renderer
            .capture(
                &rt.host.scene,
                &mut rt.assets,
                rt.project.canvas,
                rt.project.background,
            )
            .unwrap();
        assert_ne!(
            a.as_raw(),
            b.as_raw(),
            "world visibility/hierarchy must reach {path:?}"
        );
        assert_eq!(
            a.get_pixel(730, 50),
            b.get_pixel(730, 50),
            "UI overlay must survive world changes"
        );
        rt.host
            .engine
            .world
            .apply_batch(
                ClientId(1),
                &[WorldCommand::SetVisible {
                    id: 1,
                    visible: true,
                }],
            )
            .unwrap();
    }
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn original_siglus_pck_and_g00_reach_shared_raster_and_compute_pixels() {
    let state = tempfile::tempdir().unwrap();
    std::fs::create_dir(state.path().join("assets")).unwrap();
    std::fs::write(
        state.path().join("assets/Scene.pck"),
        crysirror_siglus_vm::fixture::pack_scene(&crysirror_siglus_vm::fixture::image_scene()),
    )
    .unwrap();
    std::fs::write(
        state.path().join("assets/native.g00"),
        crysirror_siglus_vm::fixture::pixel_g00(),
    )
    .unwrap();
    let mut p: serde_json::Value =
        serde_json::from_str(include_str!("../../../examples/desktop/arena.json")).unwrap();
    p["canvas"] = serde_json::json!([320, 180]);
    p["clients"] = serde_json::json!([{"name":"native","adapter":"siglus","game":"native","config":{"scene":"Scene.pck","string_codec":"plain"}}]);
    let path = state.path().join("project.json");
    std::fs::write(&path, serde_json::to_vec(&p).unwrap()).unwrap();
    let mut rt = Runtime::load(&path, &state.path().join("state")).unwrap();
    rt.tick(0, InputFrame::default()).unwrap();
    assert_eq!(rt.inspect()["sessions"][0]["engine"], "siglus");
    // Restore into a fresh asset store and render immediately: no VM tick may
    // be required to recover generated native G00 textures.
    let save = rt.snapshot().unwrap();
    let mut restored = Runtime::load(&path, &state.path().join("restored")).unwrap();
    restored.restore(&save).unwrap();
    rt = restored;
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    for mode in [RenderingPath::Raster, RenderingPath::ComputeRaytrace] {
        renderer.set_rendering_path(mode).unwrap();
        renderer
            .set_scene3d(rt.render_scene3d().unwrap().as_ref())
            .unwrap();
        renderer
            .set_engine_frame(rt.host.engine.frame(rt.project.canvas).unwrap())
            .unwrap();
        let pixels = renderer
            .capture(
                &rt.host.scene,
                &mut rt.assets,
                rt.project.canvas,
                rt.project.background,
            )
            .unwrap();
        let color = pixels.get_pixel(40, 40).0;
        assert!(
            color[1] > 180 && color[0] < 30 && color[2] < 30,
            "native interpreted object and decoded G00 on {mode:?}: {color:?}"
        );
    }
}

fn pbr_runtime(dir: &Path, shadows: bool) -> Runtime {
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    let p = serde_json::json!({"schema":2,"name":"pbr","content_revision":"1","canvas":[320,180],"assets":"assets",
        "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"pbr","systems":{"entities":[
            {"id":1,"name":"floor","geometry":{"kind":"cube"},"transform":{"translation":[0,-0.05,0],"scale":[8,0.1,8]},"color":[200,200,200,255]},
            {"id":2,"name":"box","geometry":{"kind":"cube"},"transform":{"translation":[0,0.5,0]},"color":[220,60,40,255]}]}}]});
    std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
    let mut rt = Runtime::load(&dir.join("project.json"), &dir.join("state")).unwrap();
    let env = serde_json::json!({"world":[
        {"op":"set_camera","camera":{"eye":[3,2.5,3],"target":[0,1.2,0],"up":[0,1,0],"fov_y_degrees":50,"near":0.05,"far":100}},
        {"op":"set_environment","environment":{"sun":{"direction":[1,-1,0.3],"intensity":4,"shadows":shadows}}}]});
    let batch: crysirror_scene::ServiceBatch = serde_json::from_value(env).unwrap();
    rt.host
        .engine
        .submit(rt.client_id("game").unwrap(), &batch)
        .unwrap();
    rt.tick(0, InputFrame::default()).unwrap();
    rt
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn pbr_path_renders_sky_lit_geometry_and_sun_shadows() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut shots = Vec::new();
    for shadows in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let mut rt = pbr_runtime(tmp.path(), shadows);
        let scene = rt.render_pbr().unwrap().expect("environment selects PBR");
        assert_eq!(scene.instances.len(), 2);
        let mut renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
        renderer.set_pbr_scene(Some(scene)).unwrap();
        let img = renderer
            .capture(
                &rt.host.scene,
                &mut rt.assets,
                rt.project.canvas,
                rt.project.background,
            )
            .unwrap();
        // Compute ray tracing does not silently ignore PBR content.
        renderer
            .set_rendering_path(RenderingPath::ComputeRaytrace)
            .ok();
        if renderer
            .capture(
                &rt.host.scene,
                &mut rt.assets,
                rt.project.canvas,
                rt.project.background,
            )
            .is_ok()
        {
            panic!("PBR scene must not be rendered by an unsupported path");
        }
        shots.push(img);
    }
    let lit = &shots[0];
    std::fs::create_dir_all(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist")).ok();
    lit.save(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/pbr-test.png"))
        .ok();
    // Procedural sky at the top is blue-dominant.
    let sky = lit.get_pixel(160, 2).0;
    assert!(sky[2] > sky[0] && sky[2] > 60, "sky {sky:?}");
    // The red box is lit (red channel dominant near the center).
    let center = lit.get_pixel(160, 95).0;
    assert!(
        center[0] > center[1] && center[0] > center[2],
        "box {center:?}"
    );
    // Shadows darken some floor pixels relative to the unshadowed render.
    let darker = lit
        .pixels()
        .zip(shots[1].pixels())
        .filter(|(a, b)| (b.0[1] as i32 - a.0[1] as i32) > 20)
        .count();
    assert!(darker > 200, "shadowed pixels: {darker}");
    std::fs::create_dir_all(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist")).ok();
    lit.save(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/pbr-test.png"))
        .ok();
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn terrain_and_hdr_particles_render() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("assets")).unwrap();
    let p = serde_json::json!({"schema":2,"name":"t","content_revision":"1","canvas":[320,180],"assets":"assets",
        "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"t","systems":{"entities":[
            {"id":1,"name":"land","geometry":{"kind":"terrain","resolution":97,"size":[60,60],"height":10,"seed":4}},
            {"id":2,"name":"fire","transform":{"translation":[0,8,0]},
             "particles":{"rate":600,"burst":300,"lifetime":[0.8,1.4],"speed":[2,5],"spread_degrees":30,"gravity":[0,1.5,0],"size":[1.2,0.3],"color_start":[30,12,3,1],"color_end":[4,0.5,0.1,0]}}]}}]});
    std::fs::write(
        tmp.path().join("project.json"),
        serde_json::to_vec(&p).unwrap(),
    )
    .unwrap();
    let mut rt =
        Runtime::load(&tmp.path().join("project.json"), &tmp.path().join("state")).unwrap();
    let batch: crysirror_scene::ServiceBatch = serde_json::from_value(serde_json::json!({"world":[
        {"op":"set_camera","camera":{"eye":[0,16,20],"target":[0,9,0],"up":[0,1,0],"fov_y_degrees":55,"near":0.1,"far":300}},
        {"op":"set_environment","environment":{"bloom":0.06,"exposure":-1.0,"tonemap":"aces","sun":{"direction":[0.4,-1,0.3],"intensity":4}}}]})).unwrap();
    rt.host
        .engine
        .submit(rt.client_id("game").unwrap(), &batch)
        .unwrap();
    for _ in 0..40 {
        rt.tick(16, InputFrame::default()).unwrap();
    }
    rt.finish_vfx_offline().unwrap();
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    renderer.set_pbr_scene(rt.render_pbr().unwrap()).unwrap();
    let img = renderer
        .capture(
            &rt.host.scene,
            &mut rt.assets,
            rt.project.canvas,
            rt.project.background,
        )
        .unwrap();
    img.save(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/terrain-particles-test.png"))
        .ok();
    // Terrain fills the lower half with lit, non-sky colors.
    let low = img.get_pixel(40, 170).0;
    assert!(
        low[1] > 30 && u16::from(low[2]) < u16::from(low[1]) + 40,
        "terrain {low:?}"
    );
    // The HDR fire saturates near the emitter (projected around the image center).
    let bright = (100..220)
        .flat_map(|x| (20..130).map(move |y| (x, y)))
        .filter(|&(x, y)| {
            let p = img.get_pixel(x, y).0;
            p[0] > 230 && p[1] > 120
        })
        .count();
    assert!(bright > 150, "fire pixels {bright}");
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn masked_normal_shell_extrudes_and_discards_pixels() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    let cube = serde_json::json!({"kind":"cube"});
    let front = serde_json::json!({"kind":"triangles","vertices":[[-1,-1,0],[1,-1,0],[0,1,0]],"indices":[0,1,2]});
    let back = serde_json::json!({"kind":"triangles","vertices":[[-1,-1,0],[1,-1,0],[0,1,0]],"indices":[2,1,0]});
    let mut counts = Vec::new();
    let mut centers = Vec::new();
    for (geometry, width, mask, dither) in [
        (&cube, 0.1, 255, 1.0), (&cube, 1.0, 255, 1.0), (&cube, 1.0, 255, 0.5),
        (&cube, 1.0, 0, 1.0), (&cube, 0.0, 255, 1.0),
        (&front, 1.0, 255, 1.0), (&back, 0.1, 255, 1.0), (&back, 1.0, 255, 1.0),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let assets = tmp.path().join("assets");
        std::fs::create_dir(&assets).unwrap();
        let texture_name = format!("mask-{mask}.png");
        image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 255, 255, mask]))
            .save(assets.join(&texture_name)).unwrap();
        let mat = serde_json::json!({"unlit":true,"double_sided":true,"base_color_factor":[1,0,0,1],
            "base_color_texture":texture_name,"effect":{"kind":"normal_shell","width":width,
                "distance_scale":0.5,"depth_limit":0.35,"dither":dither,"cutoff":0.5}});
        let project = serde_json::json!({"schema":2,"name":"shell","content_revision":"1",
            "canvas":[96,96],"assets":"assets","clients":[{"name":"game","adapter":"crysirror-script-v1",
            "game":"shell","systems":{"entities":[{"id":1,"name":"shell","geometry":geometry,"material":mat}]}}]});
        let path = tmp.path().join("project.json");
        std::fs::write(&path, serde_json::to_vec(&project).unwrap()).unwrap();
        let mut rt = Runtime::load(&path, &tmp.path().join("state")).unwrap();
        let setup = serde_json::from_value(serde_json::json!({"world":[
            {"op":"set_camera","camera":{"eye":[2,1,3],"target":[0,0,0],"up":[0,1,0],"fov_y_degrees":40,"near":0.1,"far":100}},
            {"op":"set_environment","environment":{"sun":null,"intensity":0,"show_sky":false,"bloom":0,"ambient_occlusion":0,"temporal_aa":false,"tonemap":"none"}}
        ]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(), &setup).unwrap();
        rt.tick(0, InputFrame::default()).unwrap();
        renderer.set_pbr_scene(rt.render_pbr().unwrap()).unwrap();
        let img = renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap();
        let mut count = 0usize;
        let mut summed_x = 0u32;
        for (x, _, p) in img.enumerate_pixels() {
            if p[0] > 200 && p[1] < 100 && p[2] < 100 {
                count += 1;
                summed_x += x;
            }
        }
        counts.push(count);
        centers.push(summed_x as f32 / count.max(1) as f32);
    }
    let [small, large, stippled, masked, zero_width, front, near_back, far_back] = counts[..] else { unreachable!() };
    assert!(small > 100 && large > 100, "{counts:?}");
    assert!(stippled.abs_diff(large / 2) < large / 15, "{counts:?}");
    assert_eq!((masked, zero_width, front), (0, 0, 0), "{counts:?}");
    assert!(near_back > 100 && far_back > 100, "{counts:?}");
    // The flat triangle moves along its object-space normal. The oblique
    // camera sees a horizontal shift as width goes from 0.1 to 1.0.
    assert!((centers[6] - centers[7]).abs() > 1.5, "{centers:?}");
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn placed_face_lines_and_distance_dependent_cloth_edges_reach_pixels() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    let mut capture = |model: serde_json::Value, mask: [u8;4], camera_z: f32, cloth: bool, painted: bool| {
        let tmp = tempfile::tempdir().unwrap();
        let assets = tmp.path().join("assets");
        std::fs::create_dir(&assets).unwrap();
        let mask_name = format!("mask-{}-{}-{}-{}.png",mask[0],mask[1],mask[2],mask[3]);
        image::RgbaImage::from_pixel(4,4,image::Rgba(mask)).save(assets.join(&mask_name)).unwrap();
        image::RgbaImage::from_pixel(8,8,image::Rgba([0u8,0,0,255])).save(assets.join("ramp.png")).unwrap();
        let mut mat = serde_json::json!({"base_color_factor":[1,1,1,1],"toon":{
            "lookup_texture":"ramp.png","shade_from_base":true,"line_model":model,
            "surface_line_texture":mask_name,"line_color":[1,0,0,1],"shadow_light":[1,1,1,1],
            "shadow_tone_override":[0,0,1,1],"ambient_scale":0}});
        if cloth {
            // At the sampled UV only the adjacent texel is opaque. A near
            // contour crosses it; at 11 world units the offsets collapse.
            let mut base = image::RgbaImage::from_pixel(2048,1,image::Rgba([255,255,255,0u8]));
            base.put_pixel(1024,0,image::Rgba([255;4]));
            base.save(assets.join("edge.png")).unwrap();
            mat["alpha_mode"] = serde_json::json!("mask");
            mat["base_color_texture"] = serde_json::json!("edge.png");
            mat["uv_scale"] = serde_json::json!([0,0]);
            mat["uv_offset"] = serde_json::json!([if painted {1024.5/2048.} else {1023.5/2048.},0.5]);
        }
        let project = serde_json::json!({"schema":2,"name":"lines","content_revision":"1","canvas":[32,32],
            "assets":"assets","clients":[{"name":"game","adapter":"crysirror-script-v1","game":"lines","systems":{"entities":[{
            "id":1,"name":"part","geometry":{"kind":"triangles","vertices":[[-20,-20,0],[20,-20,0],[20,20,0],[-20,20,0]],
            "indices":[0,1,2,0,2,3]},"material":mat}]}}]});
        let path = tmp.path().join("project.json");
        std::fs::write(&path,serde_json::to_vec(&project).unwrap()).unwrap();
        let mut rt = Runtime::load(&path,&tmp.path().join("save")).unwrap();
        let setup = serde_json::from_value(serde_json::json!({"world":[
            {"op":"set_camera","camera":{"eye":[0,0,camera_z],"target":[0,0,0],"up":[0,1,0],
                "fov_y_degrees":50,"near":0.1,"far":100}},
            {"op":"set_environment","environment":{"toon_light":{"direction":[0,0,1],"color":[1,1,1],"intensity":1,"shadows":false},
                "sun":null,"intensity":0,"show_sky":false,"bloom":0,"ambient_occlusion":0,"temporal_aa":false,"tonemap":"none"}}
        ]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(),&setup).unwrap();
        rt.tick(0,InputFrame::default()).unwrap();
        renderer.set_pbr_scene(rt.render_pbr().unwrap()).unwrap();
        renderer.capture(&rt.host.scene,&mut rt.assets,rt.project.canvas,rt.project.background).unwrap().get_pixel(16,16).0
    };
    let face = serde_json::json!({"kind":"face","nose_color":[0,1,0,1]});
    let bare = capture(face.clone(),[0,0,0,255],3.,false,false);
    let nose = capture(face.clone(),[255,0,0,255],3.,false,false);
    let lip = capture(face.clone(),[255,255,0,255],3.,false,false);
    let spec = capture(face,[255,0,255,255],3.,false,false);
    assert!(bare[2]>245 && bare[0]<5 && nose[1]>245 && nose[0]<5,"{bare:?} {nose:?}");
    assert!(lip[0]>245 && lip[1]<5 && lip==spec,"{lip:?} {spec:?}");
    let cloth = |w:f32, edge:f32| serde_json::json!({"kind":"cloth","width":w,"edge_alpha":edge,
        "mip_bias":0,"alpha_dither":0,"opacity":1,"clip":0.01,"clip_force":0});
    let near = capture(cloth(1.,1.),[255,0,255,255],3.,true,false);
    let far = capture(cloth(1.,1.),[255,0,255,255],12.,true,false);
    let off = capture(cloth(1.,0.),[255,0,255,255],3.,true,false);
    let blocked = capture(cloth(1.,1.),[0,0,255,255],3.,true,false);
    let painted = capture(cloth(0.,0.),[255,255,255,255],12.,true,true);
    assert!(near[0]>245 && near[2]<5 && painted[0]>245,"{near:?} {painted:?}");
    assert!(far==off && off==blocked && far[0]<100,"{far:?} {off:?} {blocked:?}");
    let mut force = cloth(0.,0.);
    force["opacity"] = 0.5.into();
    force["clip_force"] = 1.into();
    assert_eq!(capture(force.clone(),[0,255,255,255],3.,true,true),far);
    assert_eq!(capture(force.clone(),[255,255,255,255],3.,true,true),painted);
    assert_eq!(capture(force,[255,255,0,255],3.,true,true),far);
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn directional_lightmap_uses_atlas_uv_and_the_fragment_normal() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    let mut samples = Vec::new();
    for (offset, blue, norm) in [(0.25, 255, 255), (0.75, 255, 255), (0.75, 0, 255), (0.75, 255, 128)] {
        let tmp = tempfile::tempdir().unwrap();
        let assets = tmp.path().join("assets");
        std::fs::create_dir(&assets).unwrap();
        let mut light = image::RgbaImage::new(2, 1);
        light.put_pixel(0, 0, image::Rgba([64, 0, 0, 255]));
        light.put_pixel(1, 0, image::Rgba([0, 64, 0, 255]));
        light.save(assets.join("radiance.png")).unwrap();
        let dir = format!("dir-{blue}-{norm}.png");
        image::RgbaImage::from_pixel(2, 1, image::Rgba([128,128,blue,norm])).save(assets.join(&dir)).unwrap();
        let mat = serde_json::json!({"metallic_factor":0,"roughness_factor":1,
            "occlusion_texture":"radiance.png","metallic_roughness_texture":dir,
            "effect":{"kind":"directional_lightmap","scale":[0,0],"offset":[offset,0.5]}});
        let project = serde_json::json!({"schema":2,"name":"lightmap","content_revision":"1","canvas":[32,32],
            "assets":"assets","clients":[{"name":"game","adapter":"crysirror-script-v1","game":"test","systems":{
            "entities":[{"id":1,"name":"surface","geometry":{"kind":"triangles","vertices":[[-2,-2,0],[2,-2,0],[2,2,0],[-2,2,0]],
            "indices":[0,1,2,0,2,3]},"material":mat}]}}]});
        let path = tmp.path().join("project.json");
        std::fs::write(&path, serde_json::to_vec(&project).unwrap()).unwrap();
        let mut rt = Runtime::load(&path, &tmp.path().join("state")).unwrap();
        let setup = serde_json::from_value(serde_json::json!({"world":[
            {"op":"set_camera","camera":{"eye":[0,0,5],"target":[0,0,0],"up":[0,1,0],"fov_y_degrees":50,"near":0.1,"far":100}},
            {"op":"set_environment","environment":{"sun":null,"intensity":0,"show_sky":false,
                "bloom":0,"ambient_occlusion":0,"temporal_aa":false,"tonemap":"none"}}
        ]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(), &setup).unwrap();
        rt.tick(0, InputFrame::default()).unwrap();
        renderer.set_pbr_scene(rt.render_pbr().unwrap()).unwrap();
        let img = renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap();
        samples.push(img.get_pixel(16, 16).0);
    }
    let [red, green, away, double] = samples[..] else { unreachable!() };
    assert!(red[0] > 90 && red[1] < 5 && green[1] > 90 && green[0] < 5, "{samples:?}");
    assert!(away[1] < 5 && double[1] > green[1] + 35, "{samples:?}");
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn toon_shadow_tone_override_blends_after_lighting() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    let mut samples = Vec::new();
    for (weight, gate, coverage) in [(0.0, 0, 0), (0.25, 0, 0), (1.0, 0, 0), (1.0, 255, 128), (1.0, 0, 255), (1.0, 255, 255)] {
        let tmp = tempfile::tempdir().unwrap();
        let assets = tmp.path().join("assets");
        std::fs::create_dir(&assets).unwrap();
        // Zero red across the ramp selects the fully shaded side.
        image::RgbaImage::from_pixel(8, 8, image::Rgba([0, 0, 0, 255]))
            .save(assets.join("ramp.png")).unwrap();
        let line = format!("line-{gate}-{coverage}.png");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([gate,coverage,0,255]))
            .save(assets.join(&line)).unwrap();
        let material = serde_json::json!({"toon":{
            "surface_line_texture":line,"line_color":[1,0,0,1],
            "lookup_texture":"ramp.png","shade_from_base":true,
            "shadow_light":[1,1,1,1],"ambient_scale":0,
            "shadow_tone_override":[0,1,0,weight]
        }});
        let project = serde_json::json!({
            "schema":2,"name":"toon-override","content_revision":"1","canvas":[32,32],
            "assets":"assets","clients":[{"name":"game","adapter":"crysirror-script-v1",
            "game":"toon","systems":{"entities":[{"id":1,"name":"face",
            "geometry":{"kind":"triangles","vertices":[[-2,-2,0],[2,-2,0],[2,2,0],[-2,2,0]],
                        "indices":[0,1,2,0,2,3]},"material":material}]}}]
        });
        let path = tmp.path().join("project.json");
        std::fs::write(&path, serde_json::to_vec(&project).unwrap()).unwrap();
        let mut rt = Runtime::load(&path, &tmp.path().join("state")).unwrap();
        let setup = serde_json::from_value(serde_json::json!({"world":[
            {"op":"set_camera","camera":{"eye":[0,0,5],"target":[0,0,0],"up":[0,1,0],
                                        "fov_y_degrees":50,"near":0.1,"far":100}},
            {"op":"set_environment","environment":{"toon_light":{"direction":[0,0,1],
                "color":[1,1,1],"intensity":1,"shadows":false},"sun":null,"intensity":0,
                "show_sky":false,"bloom":0,"ambient_occlusion":0,"temporal_aa":false,"tonemap":"none"}}
        ]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(), &setup).unwrap();
        rt.tick(0, InputFrame::default()).unwrap();
        renderer.set_pbr_scene(rt.render_pbr().unwrap()).unwrap();
        let img = renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap();
        samples.push(img.get_pixel(16, 16).0);
    }
    let [original, quarter, green, half_line, gated, full_line] = samples.as_slice() else { unreachable!() };
    assert!(original[0] > 40 && original[2] > 40, "{samples:?}");
    assert!(green[1] > 245 && green[0] < 5 && green[2] < 5, "{samples:?}");
    let linear = |c: u8| {
        let x = f32::from(c) / 255.;
        if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
    };
    assert_eq!(gated, green);
    assert!((linear(full_line[0]) - 0.95).abs() < 0.015 && full_line[1] < 5, "{samples:?}");
    for c in 0..3 {
        let expected_line = linear(green[c]) * (127. / 255.) + linear(full_line[c]) * (128. / 255.);
        assert!((linear(half_line[c]) - expected_line).abs() < 0.015, "{samples:?}");
        let expected = 0.75 * linear(original[c]) + 0.25 * linear(green[c]);
        assert!((linear(quarter[c]) - expected).abs() < 0.015, "{samples:?}");
    }
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn engine_material_alpha_sort_depth_opacity_and_unlit_reach_pixels() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    let quad = serde_json::json!({"kind":"triangles","vertices":[[-2,-2,0],[2,-2,0],[2,2,0],[-2,2,0]],"indices":[0,1,2,0,2,3]});
    for (name, mode, opacity, channel, front, expected) in [
        ("sorted", "blend", false, false, false, [0.5, 0.25, 0.25]),
        ("depth writer before normal transparency", "blend", false, false, false, [0.5, 0.5, 0.]),
        ("near queue first", "blend", false, false, false, [0.5, 0.5, 0.]),
        ("far queue first", "blend", false, false, false, [0.5, 0.25, 0.25]),
        ("early writer off", "blend", false, false, false, [0.25, 0.25, 0.5]),
        ("late writer on", "blend", false, false, false, [0.5, 0.5, 0.]),
        ("late writer off", "blend", false, false, false, [0.25, 0.25, 0.5]),
        ("cull front", "blend", false, false, false, [0., 0.5, 0.5]),
        (
            "premultiplied",
            "premultiplied",
            false,
            false,
            false,
            [0.5, 0.25, 0.25],
        ),
        ("additive", "additive", false, false, false, [0.5, 0.5, 0.5]),
        (
            "independent opacity red",
            "blend",
            true,
            false,
            false,
            [0.25098, 0.37451, 0.37451],
        ),
        (
            "independent opacity alpha",
            "blend",
            true,
            true,
            false,
            [0.5, 0.25, 0.25],
        ),
        (
            "opaque occlusion",
            "blend",
            false,
            false,
            true,
            [0., 1., 0.],
        ),
        (
            "depth fade",
            "blend",
            false,
            false,
            false,
            [0.25, 0.375, 0.375],
        ),
        (
            "TAA history",
            "blend",
            false,
            false,
            false,
            [0.5, 0.25, 0.25],
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("assets")).unwrap();
        image::RgbaImage::from_pixel(1, 1, image::Rgba([128, 128, 128, 255]))
            .save(tmp.path().join("assets/opacity.png"))
            .unwrap();
        let mut near = serde_json::json!({"base_color_factor":[1,0,0,0.5],"alpha_mode":mode,"unlit":true,"opacity_texture":if opacity{Some("opacity.png")}else{None},"opacity_from_alpha":channel,"depth_fade":if name=="depth fade"{4.0}else{0.0}});
        let mut far = serde_json::json!({"base_color_factor":[0,0,1,0.5],"alpha_mode":"blend","unlit":true});
        match name {
            "depth writer before normal transparency" => near["raster_queue"] = serde_json::json!({"order":2470,"depth_write":true}),
            "early writer off" | "late writer on" | "late writer off" => {
                let order = if name == "early writer off" {2465} else {3005};
                near["raster_queue"] = serde_json::json!({"order":order,"depth_write":name == "late writer on"});
                far["raster_queue"] = serde_json::json!({"order":order+1,"depth_write":true});
            }
            "cull front" => {
                near["double_sided"] = true.into();
                near["raster_queue"] = serde_json::json!({"order":2470,"depth_write":true,"cull_front":true});
            }
            "near queue first" | "far queue first" => {
                let near_first = name == "near queue first";
                near["raster_queue"] = serde_json::json!({"order":if near_first {2470} else {2471},"depth_write":true});
                far["raster_queue"] = serde_json::json!({"order":if near_first {2471} else {2470},"depth_write":true});
            }
            _ => {}
        }
        let p = serde_json::json!({"schema":2,"name":"material-pixels","content_revision":"1","canvas":[64,64],"assets":"assets","clients":[{"name":"game","adapter":"crysirror-script-v1","game":"materials","systems":{"entities":[
         {"id":1,"name":"background","geometry":quad,"transform":{"translation":[0,0,if front{2.}else{-1.}]},"material":{"base_color_factor":[0,1,0,1],"unlit":true}},
         {"id":2,"name":"near-red-inserted-first","geometry":quad,"transform":{"translation":[0,0,1]},"material":near},
         {"id":3,"name":"far-blue-inserted-last","geometry":quad,"material":far},
         {"id":4,"name":"invisible-mask-in-front","geometry":quad,"transform":{"translation":[0,0,3]},"material":{"base_color_factor":[1,1,1,0.1],"alpha_mode":"mask","alpha_cutoff":0.5,"unlit":true}}
        ]}}]});
        std::fs::write(
            tmp.path().join("project.json"),
            serde_json::to_vec(&p).unwrap(),
        )
        .unwrap();
        let mut rt =
            Runtime::load(&tmp.path().join("project.json"), &tmp.path().join("state")).unwrap();
        let commands:crysirror_scene::ServiceBatch=serde_json::from_value(serde_json::json!({"world":[{"op":"set_camera","camera":{"eye":[0,0,5],"target":[0,0,0],"up":[0,1,0],"fov_y_degrees":50,"near":0.1,"far":100}},{"op":"set_environment","environment":{"sun":null,"intensity":0,"show_sky":false,"bloom":0,"ambient_occlusion":0,"temporal_aa":name=="TAA history","tonemap":"none"}}]})).unwrap();
        rt.host
            .engine
            .submit(rt.client_id("game").unwrap(), &commands)
            .unwrap();
        rt.tick(0, InputFrame::default()).unwrap();
        renderer.set_pbr_scene(rt.render_pbr().unwrap()).unwrap();
        let image = renderer
            .capture(
                &rt.host.scene,
                &mut rt.assets,
                rt.project.canvas,
                rt.project.background,
            )
            .unwrap();
        let actual = image.get_pixel(32, 32).0;
        let srgb = |v: f32| {
            ((if v <= 0.0031308 {
                v * 12.92
            } else {
                1.055 * v.powf(1. / 2.4) - 0.055
            }) * 255.)
                .round() as u8
        };
        for i in 0..3 {
            assert!(
                actual[i].abs_diff(srgb(expected[i])) <= 5,
                "{name}: actual {actual:?}, expected linear {expected:?}"
            );
        }
        if name == "TAA history" {
            let remove: crysirror_scene::ServiceBatch = serde_json::from_value(
                serde_json::json!({"world":[{"op":"despawn","id":2},{"op":"despawn","id":3}]}),
            )
            .unwrap();
            rt.host
                .engine
                .submit(rt.client_id("game").unwrap(), &remove)
                .unwrap();
            renderer.set_pbr_scene(rt.render_pbr().unwrap()).unwrap();
            let cleared = renderer
                .capture(
                    &rt.host.scene,
                    &mut rt.assets,
                    rt.project.canvas,
                    rt.project.background,
                )
                .unwrap()
                .get_pixel(32, 32)
                .0;
            assert!(
                cleared[0] < 5 && cleared[1] > 250 && cleared[2] < 5,
                "removed transparent surfaces leaked into opaque TAA history: {cleared:?}"
            );
        }
    }
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn alpha_mask_invisible_surface_does_not_cast_solid_shadow() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    for (name, material) in [
        (
            "base alpha",
            serde_json::json!({"alpha_mode":"mask","base_color_factor":[1,0,0,0],"alpha_cutoff":0.5}),
        ),
        (
            "dissolve",
            serde_json::json!({"alpha_mode":"mask","effect":{"kind":"dissolve","threshold":1}}),
        ),
        (
            "developer coverage",
            serde_json::json!({"alpha_mode":"mask","effect":{"kind":"custom","asset":"invisible.wgsl"}}),
        ),
    ] {
        let mut shots = Vec::new();
        for shadows in [true, false] {
            let tmp = tempfile::tempdir().unwrap();
            let mut rt = pbr_runtime(tmp.path(), shadows);
            std::fs::write(tmp.path().join("assets/invisible.wgsl"),"fn crysirror_surface(i:SurfaceInput)->SurfaceOutput{var o=surface_default(i);o.color.a=0.0;return o;}").unwrap();
            let batch = serde_json::from_value(
                serde_json::json!({"world":[{"op":"set_material","id":2,"material":material}]}),
            )
            .unwrap();
            rt.host
                .engine
                .submit(rt.client_id("game").unwrap(), &batch)
                .unwrap();
            let mut renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
            renderer.set_pbr_scene(rt.render_pbr().unwrap()).unwrap();
            shots.push(
                renderer
                    .capture(
                        &rt.host.scene,
                        &mut rt.assets,
                        rt.project.canvas,
                        rt.project.background,
                    )
                    .unwrap(),
            );
        }
        let darker = shots[0]
            .pixels()
            .zip(shots[1].pixels())
            .filter(|(a, b)| b.0[1] as i32 - a.0[1] as i32 > 20)
            .count();
        assert!(
            darker < 40,
            "{name}: invisible surface left a solid shadow: {darker} pixels"
        );
    }
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn material_opacity_textures_resolve_under_each_client_capability_root() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let t = tempfile::tempdir().unwrap();
    for (name, value) in [("a", 0), ("b", 255)] {
        std::fs::create_dir_all(t.path().join(format!("assets/{name}"))).unwrap();
        image::RgbaImage::from_pixel(1, 1, image::Rgba([value, value, value, 255]))
            .save(t.path().join(format!("assets/{name}/opacity.png")))
            .unwrap();
    }
    let mut clients = Vec::new();
    for (name, x) in [("a", -1.3), ("b", 1.3)] {
        clients.push(serde_json::json!({"name":name,"adapter":"crysirror-script-v1","game":"materials","asset_prefix":name,"systems":{"entities":[{"id":1,"name":"pane","geometry":{"kind":"triangles","vertices":[[-1,-1,0],[1,-1,0],[1,1,0],[-1,1,0]],"indices":[0,1,2,0,2,3]},"transform":{"translation":[x,0,0]},"material":{"alpha_mode":"blend","unlit":true,"base_color_factor":[1,0,0,1],"opacity_texture":"opacity.png"}}]}}));
    }
    let p = serde_json::json!({"schema":2,"name":"scoped-materials","content_revision":"1","canvas":[128,64],"assets":"assets","clients":clients});
    std::fs::write(
        t.path().join("project.json"),
        serde_json::to_vec(&p).unwrap(),
    )
    .unwrap();
    let mut rt = Runtime::load(&t.path().join("project.json"), &t.path().join("state")).unwrap();
    let batch=serde_json::from_value(serde_json::json!({"world":[{"op":"set_camera","camera":{"eye":[0,0,5],"target":[0,0,0],"up":[0,1,0],"fov_y_degrees":50,"near":0.1,"far":100}},{"op":"set_environment","environment":{"sun":null,"intensity":0,"show_sky":false,"bloom":0,"temporal_aa":false,"tonemap":"none"}}]})).unwrap();
    rt.host
        .engine
        .submit(rt.client_id("a").unwrap(), &batch)
        .unwrap();
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    renderer.set_pbr_scene(rt.render_pbr().unwrap()).unwrap();
    let image = renderer
        .capture(
            &rt.host.scene,
            &mut rt.assets,
            rt.project.canvas,
            rt.project.background,
        )
        .unwrap();
    assert!(image.get_pixel(46, 32).0[0] < 5);
    assert!(image.get_pixel(82, 32).0[0] > 250);
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn developer_surface_shaders_scope_parameters_time_and_errors_reach_pixels() {
    let t = tempfile::tempdir().unwrap();
    for (name, color) in [("a", "1.0,0.0,0.0"), ("b", "0.0,0.0,1.0")] {
        std::fs::create_dir_all(t.path().join(format!("assets/{name}"))).unwrap();
        let code=format!("fn crysirror_surface(i:SurfaceInput)->SurfaceOutput {{var o=surface_default(i);o.color=vec4<f32>({color},clamp(i.parameters[0].x+i.time*0.25,0.0,1.0));return o;}}");
        std::fs::write(t.path().join(format!("assets/{name}/effect.wgsl")), code).unwrap();
    }
    let clients:Vec<_>=[("a",-1.3,0.5),("b",1.3,1.0)].into_iter().map(|(name,x,alpha)|serde_json::json!({"name":name,"adapter":"crysirror-script-v1","game":"effects","asset_prefix":name,"systems":{"entities":[{"id":1,"name":"pane","geometry":{"kind":"triangles","vertices":[[-1,-1,0],[1,-1,0],[1,1,0],[-1,1,0]],"indices":[0,1,2,0,2,3]},"transform":{"translation":[x,0,0]},"material":{"alpha_mode":"blend","unlit":true,"effect":{"kind":"custom","asset":"effect.wgsl","parameters":[[alpha,0,0,0],[0,0,0,0],[0,0,0,0],[0,0,0,0]]}}}]}})).collect();
    let p = serde_json::json!({"schema":2,"name":"shader-scope","content_revision":"1","canvas":[128,64],"assets":"assets","clients":clients});
    std::fs::write(
        t.path().join("project.json"),
        serde_json::to_vec(&p).unwrap(),
    )
    .unwrap();
    let mut rt = Runtime::load(&t.path().join("project.json"), &t.path().join("state")).unwrap();
    let setup=serde_json::from_value(serde_json::json!({"world":[{"op":"set_camera","camera":{"eye":[0,0,5],"target":[0,0,0],"up":[0,1,0],"fov_y_degrees":50,"near":0.1,"far":100}},{"op":"set_environment","environment":{"sun":null,"intensity":0,"show_sky":false,"bloom":0,"temporal_aa":false,"tonemap":"none"}}]})).unwrap();
    let a = rt.client_id("a").unwrap();
    rt.host.engine.submit(a, &setup).unwrap();
    rt.tick(0, InputFrame::default()).unwrap();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    renderer.set_pbr_scene(rt.render_pbr().unwrap()).unwrap();
    let before = renderer
        .capture(
            &rt.host.scene,
            &mut rt.assets,
            rt.project.canvas,
            [0, 0, 0, 255],
        )
        .unwrap();
    assert!(
        before.get_pixel(46, 32).0[0].abs_diff(188) < 4,
        "half-alpha red {:?}",
        before.get_pixel(46, 32)
    );
    assert!(
        before.get_pixel(82, 32).0[2] > 250,
        "client b uses its blue code asset"
    );
    rt.tick(2000, InputFrame::default()).unwrap();
    renderer.set_pbr_scene(rt.render_pbr().unwrap()).unwrap();
    let after = renderer
        .capture(
            &rt.host.scene,
            &mut rt.assets,
            rt.project.canvas,
            [0, 0, 0, 255],
        )
        .unwrap();
    assert!(
        after.get_pixel(46, 32).0[0] > 250,
        "shader time comes from world simulation"
    );
    std::fs::write(t.path().join("assets/a/bad.wgsl"), "fn broken shader").unwrap();
    let bad=serde_json::from_value(serde_json::json!({"world":[{"op":"set_material","id":1,"material":{"effect":{"kind":"custom","asset":"bad.wgsl"}}}]})).unwrap();
    rt.host.engine.submit(a, &bad).unwrap();
    renderer.set_pbr_scene(rt.render_pbr().unwrap()).unwrap();
    let error = renderer
        .capture(
            &rt.host.scene,
            &mut rt.assets,
            rt.project.canvas,
            [0, 0, 0, 255],
        )
        .unwrap_err();
    let message = format!("{error:#}");
    assert!(
        message.contains("bad.wgsl") && message.contains("ABI v1"),
        "{message}"
    );
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn shader_presets_and_authored_uv_custom_waves_animate_in_native_data_project() {
    let t = tempfile::tempdir().unwrap();
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/shader-effects/project.json");
    let mut rt = Runtime::load(&path, t.path()).unwrap();
    rt.project.canvas = [640, 270];
    rt.tick(0, InputFrame::default()).unwrap();
    let setup=serde_json::from_value(serde_json::json!({"world":[{"op":"set_environment","environment":{"sun":null,"intensity":0,"show_sky":false,"bloom":0,"temporal_aa":false,"tonemap":"none"}}]})).unwrap();
    let c = rt.client_id("game").unwrap();
    rt.host.engine.submit(c, &setup).unwrap();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    let mut frames = Vec::new();
    for time in [0, 3000] {
        rt.tick(time, InputFrame::default()).unwrap();
        renderer.set_pbr_scene(rt.render_pbr().unwrap()).unwrap();
        frames.push(
            renderer
                .capture(
                    &rt.host.scene,
                    &mut rt.assets,
                    rt.project.canvas,
                    [0, 0, 0, 255],
                )
                .unwrap(),
        );
    }
    let changed = |left: u32, right: u32| {
        (left..right)
            .flat_map(|x| (50..220).map(move |y| (x, y)))
            .filter(|&(x, y)| {
                frames[0].get_pixel(x, y).0[..3]
                    .iter()
                    .zip(frames[1].get_pixel(x, y).0[..3].iter())
                    .any(|(a, b)| a.abs_diff(*b) > 10)
            })
            .count()
    };
    assert!(
        changed(30, 175) > 200,
        "fog noise animates through authored UVs"
    );
    assert!(changed(470, 620) > 200, "developer WGSL waves animate");
    assert_eq!(
        changed(185, 310),
        0,
        "fresnel is stable when camera and geometry are static"
    );
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn clustered_point_and_spot_lights_light_only_their_regions() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let shot = |lights_on: bool, resolve: Option<bool>| {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        let mut p = serde_json::json!({"schema":2,"name":"lights","content_revision":"1","canvas":[320,180],"assets":"assets",
            "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"lights","systems":{"entities":[
                {"id":1,"name":"floor","geometry":{"kind":"cube"},"transform":{"translation":[0,-0.05,0],"scale":[10,0.1,10]},"color":[230,230,230,255]},
                {"id":2,"name":"red point","transform":{"translation":[-2,0.5,0]},
                 "light":{"color":[1,0.1,0.05],"intensity":0.6,"range":4,"enabled":lights_on}},
                {"id":3,"name":"blue spot","transform":{"translation":[2,2,0],"rotation_degrees":[-90,0,0]},
                 "light":{"shape":{"kind":"spot","inner_degrees":15,"outer_degrees":25},"color":[0.1,0.3,1],"intensity":12,"range":6,"enabled":lights_on}}]}}]});
        if resolve.is_some() {
            p["clients"][0]["systems"]["entities"][0]["material"]=serde_json::json!({"effect":{"kind":"screen_local_diffuse"},"base_color_factor":[0.65,0.65,0.65,1],"metallic_factor":0.,"specular_factor":0.});
        }
        std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
        let mut rt = Runtime::load(&dir.join("project.json"), &dir.join("state")).unwrap();
        let env = serde_json::json!({"world":[
            {"op":"set_camera","camera":{"eye":[0,6,6],"target":[0,0,0],"up":[0,1,0],"fov_y_degrees":50,"near":0.05,"far":100}},
            {"op":"set_environment","environment":{"screen_surface_lighting":resolve.unwrap_or(false),"sun":null,"intensity":0,"show_sky":false,"bloom":0,"ambient_occlusion":0,"temporal_aa":false}}]});
        let batch: crysirror_scene::ServiceBatch = serde_json::from_value(env).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(), &batch).unwrap();
        rt.tick(0, InputFrame::default()).unwrap();
        let scene = rt.render_pbr().unwrap().expect("environment selects PBR");
        assert_eq!(scene.lights.len(), if lights_on { 2 } else { 0 });
        let mut renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
        renderer.set_pbr_scene(Some(scene)).unwrap();
        renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap()
    };
    let lit = shot(true,None);
    let dark = shot(false,None);
    std::fs::create_dir_all(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist")).ok();
    lit.save(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/lights-test.png")).ok();
    let view = glam::Mat4::look_at_rh(glam::Vec3::new(0., 6., 6.), glam::Vec3::ZERO, glam::Vec3::Y);
    let proj = glam::Mat4::perspective_rh(50f32.to_radians(), 320. / 180., 0.05, 100.);
    let px = |x: f32, z: f32| {
        let c = proj * view * glam::Vec4::new(x, 0., z, 1.);
        let (nx, ny) = (c.x / c.w, c.y / c.w);
        (((nx + 1.) * 0.5 * 320.) as u32, ((1. - ny) * 0.5 * 180.) as u32)
    };
    let at = |img: &image::RgbaImage, (x, y): (u32, u32)| img.get_pixel(x, y).0.map(u32::from);
    // Without lights, sun or IBL the floor is black.
    let black = at(&dark, px(-2., 0.));
    assert!(black[0] < 8 && black[1] < 8 && black[2] < 8, "unlit floor {black:?}");
    // Under the point light: red dominant and bright.
    let red = at(&lit, px(-2., 0.));
    assert!(red[0] > 120 && red[0] > red[2] * 3, "point light {red:?}");
    // Under the spot: blue dominant.
    let blue = at(&lit, px(2., 0.));
    assert!(blue[2] > 120 && blue[2] > blue[0] * 2, "spot light {blue:?}");
    // Outside the spot cone (radius ≈ 0.93 m) but within range: dark.
    let outside = at(&lit, px(2., 1.6));
    assert!(outside[2] < 25, "spot cone must cut off: {outside:?}");
    // Beyond the point light's range: dark.
    let far = at(&lit, px(-4.8, -3.5));
    assert!(far[0] < 10, "range window must end the light: {far:?}");
    // The same sphere must not be added again in the material after
    // resolving it; the separate spot branch must remain active.
    let f=shot(true,Some(false));
    let s=shot(true,Some(true));
    for (x,z) in [(-2.,0.),(-1.6,0.),(2.,0.),(-4.8,-3.5)] {
        let original=at(&f,px(x,z));let screen=at(&s,px(x,z));
        eprintln!("screen surface at {x},{z}: inline={original:?}, resolved={screen:?}");
        assert!((0..3).all(|i|original[i].abs_diff(screen[i])<=3),"double-count, wrong units, or an unexpected spot contribution at {x},{z}: {original:?} vs {screen:?}");
    }
    assert!(at(&s,px(-2.,0.))[0]>120 && at(&s,px(2.,0.))[2]>120);
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn directional_and_ambient_volumes_and_exponent_falloff_stay_inside_their_ranges() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    let p = serde_json::json!({"schema":2,"name":"volumes","content_revision":"1","canvas":[320,180],"assets":"assets",
        "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"volumes","systems":{"entities":[
            {"id":1,"name":"floor","geometry":{"kind":"cube"},"transform":{"translation":[0,-0.05,0],"scale":[10,0.1,10]},"color":[230,230,230,255]},
            {"id":2,"name":"green directional volume","transform":{"translation":[-2.5,0,0],"rotation_degrees":[-90,0,0]},
             "light":{"shape":{"kind":"directional"},"color":[0.1,1,0.1],"intensity":3,"range":1.2}},
            {"id":3,"name":"blue ambient volume","transform":{"translation":[0,0,0]},
             "light":{"shape":{"kind":"ambient"},"color":[0.1,0.2,1],"intensity":6,"range":1.2}},
            {"id":4,"name":"red exponent point","transform":{"translation":[2.5,0.3,0]},
             "light":{"color":[1,0.1,0.1],"intensity":3,"range":1.2,"falloff":{"kind":"exponent","exponent":2}}}]}}]});
    std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
    let mut rt = Runtime::load(&dir.join("project.json"), &dir.join("state")).unwrap();
    let env = serde_json::json!({"world":[
        {"op":"set_camera","camera":{"eye":[0,6,6],"target":[0,0,0],"up":[0,1,0],"fov_y_degrees":50,"near":0.05,"far":100}},
        {"op":"set_environment","environment":{"sun":null,"intensity":0,"show_sky":false,"bloom":0,"ambient_occlusion":0,"temporal_aa":false}}]});
    let batch: crysirror_scene::ServiceBatch = serde_json::from_value(env).unwrap();
    rt.host.engine.submit(rt.client_id("game").unwrap(), &batch).unwrap();
    rt.tick(0, InputFrame::default()).unwrap();
    let scene = rt.render_pbr().unwrap().unwrap();
    assert_eq!(scene.lights.len(), 3);
    let mut renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
    renderer.set_pbr_scene(Some(scene)).unwrap();
    let img = renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap();
    std::fs::create_dir_all(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist")).ok();
    img.save(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/light-volumes-test.png")).ok();
    let view = glam::Mat4::look_at_rh(glam::Vec3::new(0., 6., 6.), glam::Vec3::ZERO, glam::Vec3::Y);
    let proj = glam::Mat4::perspective_rh(50f32.to_radians(), 320. / 180., 0.05, 100.);
    let at = |x: f32, z: f32| {
        let c = proj * view * glam::Vec4::new(x, 0., z, 1.);
        let (nx, ny) = (c.x / c.w, c.y / c.w);
        img.get_pixel(((nx + 1.) * 0.5 * 320.) as u32, ((1. - ny) * 0.5 * 180.) as u32).0.map(u32::from)
    };
    let green = at(-2.5, 0.);
    assert!(green[1] > 100 && green[1] > green[0] * 2 && green[1] > green[2] * 2, "directional volume {green:?}");
    let blue = at(0., 0.);
    assert!(blue[2] > 100 && blue[2] > blue[0] * 2, "ambient volume {blue:?}");
    let red = at(2.5, 0.);
    assert!(red[0] > 100 && red[0] > red[1] * 2, "exponent point {red:?}");
    // Outside every range (between the volumes, and far away) stays black.
    for (x, z) in [(-1.25, 0.), (1.25, 0.), (0., 2.5)] {
        let c = at(x, z);
        assert!(c[0] < 10 && c[1] < 10 && c[2] < 10, "outside volumes at ({x},{z}): {c:?}");
    }
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn two_channel_normal_maps_and_specular_strength_change_shading() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let shot = |material: serde_json::Value, sun: bool| {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        image::RgbaImage::from_pixel(1, 1, image::Rgba([128, 128, 255, 230])).save(dir.join("assets/n.png")).unwrap();
        for (name, c) in [("on.png",[0,255,0,255]), ("off.png",[255,0,255,255])] {
            image::RgbaImage::from_pixel(1,1,image::Rgba(c)).save(dir.join("assets").join(name)).unwrap();
        }
        let p = serde_json::json!({"schema":2,"name":"mat","content_revision":"1","canvas":[160,90],"assets":"assets",
            "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"mat","systems":{"entities":[
                {"id":1,"name":"floor","geometry":{"kind":"cube"},"transform":{"translation":[0,-0.05,0],"scale":[20,0.1,20]},"material":material}]}}]});
        std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
        let mut rt = Runtime::load(&dir.join("project.json"), &dir.join("state")).unwrap();
        let env = if sun {
            serde_json::json!({"sun":{"direction":[0,-1,0],"intensity":3,"shadows":false},"intensity":0,"show_sky":false,"bloom":0,"ambient_occlusion":0,"temporal_aa":false})
        } else {
            serde_json::json!({"sun":null,"intensity":1,"show_sky":false,"bloom":0,"ambient_occlusion":0,"temporal_aa":false})
        };
        let batch: crysirror_scene::ServiceBatch = serde_json::from_value(serde_json::json!({"world":[
            {"op":"set_camera","camera":{"eye":[0,1.5,6],"target":[0,0,0],"up":[0,1,0],"fov_y_degrees":50,"near":0.05,"far":100}},
            {"op":"set_environment","environment":env}]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(), &batch).unwrap();
        rt.tick(0, InputFrame::default()).unwrap();
        let mut renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
        renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
        let img = renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap();
        let p = img.get_pixel(80, 70).0;
        p[0] as u32 + p[1] as u32 + p[2] as u32
    };
    let flat = shot(serde_json::json!({}), true);
    let rgb = shot(serde_json::json!({"normal_texture":"n.png","normal_encoding":"rgb"}), true);
    let ag = shot(serde_json::json!({"normal_texture":"n.png","normal_encoding":"ag"}), true);
    // (128,128,255) is flat as RGB; alpha 230 tilts X by ~0.8 as DXT5nm.
    assert!(rgb.abs_diff(flat) <= 6, "rgb flat {rgb} vs {flat}");
    assert!(ag + 60 < flat, "ag tilt must darken an overhead-lit floor: {ag} vs {flat}");
    // Black albedo: only specular reflection of the environment remains.
    let spec = shot(serde_json::json!({"base_color_factor":[0,0,0,1],"roughness_factor":0.2}), false);
    let none = shot(serde_json::json!({"base_color_factor":[0,0,0,1],"roughness_factor":0.2,"specular_factor":0}), false);
    assert!(spec > none + 15 && none <= 3, "specular strength: {spec} vs {none}");
    // The green mask multiplies the entire authored local highlight. A
    // reflecting environment alone lights neither mask even at grazing angles.
    let local = |mask| serde_json::json!({"base_color_factor":[0,0,0,1],"specular_texture":mask,
        "effect":{"kind":"masked_local_gloss","tint":[1,1,1],"strength":1,"exponent":4,
                  "second_strength":0.2,"second_exponent":8}});
    let lit_on = shot(local("on.png"), true);
    let lit_off = shot(local("off.png"), true);
    let ambient_on = shot(local("on.png"), false);
    assert!(lit_on > lit_off + 45 && lit_off <= 3 && ambient_on <= 3,
        "masked local highlight: lit={lit_on}, masked={lit_off}, environment only={ambient_on}");

}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn layered_blinn_lobes_and_green_specular_masks_reach_pixels() {
    use serde_json::json;
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    std::fs::create_dir(path.join("assets")).unwrap();
    for (name, color) in [("low.png", [255, 0, 0, 255]), ("high.png", [0, 255, 0, 255]), ("shifted.png", [0, 102, 0, 255]), ("center.png", [0, 128, 0, 255]),
        ("n-flat.png",[128,128,255,255]),("n-against.png",[38,128,255,255]),("n-with.png",[217,128,255,255])] {
        image::RgbaImage::from_pixel(1, 1, image::Rgba(color)).save(path.join("assets").join(name)).unwrap();
    }
    // A real _AUX.w of 0.5 instead of the primitive fallback of 1.
    // The original result scale puts height .3 at zero, .5 at half and .7 at one.
    let mut bin = Vec::new();
    for v in [-1f32,-1.,0., 1.,-1.,0., 0.,1.,0., 0.,0.,1., 0.,0.,1., 0.,0.,1.,
        1.,1.,1.,0.5, 1.,1.,1.,0.5, 1.,1.,1.,0.5,
        0.8,0.,0.6,1., 0.8,0.,0.6,1., 0.8,0.,0.6,1.] { bin.extend_from_slice(&v.to_le_bytes()); }
    let geometry = json!({"asset":{"version":"2.0"},"buffers":[{"uri":"panel.bin","byteLength":bin.len()}],
        "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":36},
                       {"buffer":0,"byteOffset":72,"byteLength":48},{"buffer":0,"byteOffset":120,"byteLength":48}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[-1,-1,0],"max":[1,1,0]},
                     {"bufferView":1,"componentType":5126,"count":3,"type":"VEC3"},
                     {"bufferView":2,"componentType":5126,"count":3,"type":"VEC4"},
                     {"bufferView":3,"componentType":5126,"count":3,"type":"VEC4"}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"NORMAL":1,"_AUX":2,"TANGENT":3}}]}],
        "nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}],"scene":0});
    std::fs::write(path.join("assets/panel.bin"),bin).unwrap();
    std::fs::write(path.join("assets/panel.gltf"),serde_json::to_vec(&geometry).unwrap()).unwrap();
    let normal_shot = |sun: bool, height: &str, side: &str, top: &str, normal: &str, first_normal: Option<&str>| {
        let material = json!({"base_color_factor":[0,0,0,1],"normal_texture":normal,"normal_encoding":"rg",
            "effect":{"kind":"layered_blinn","softness":0.2,"mask_power":1,"intensity":if sun {0} else {1},"specular_scale":1,"specular_exponent":8},
            "occlusion_texture":height,"metallic_roughness_texture":side,"opacity_texture":top});
        let panel=|id,mat|json!({"id":id,"name":format!("panel-{id}"),"geometry":{"kind":"model","asset":"panel.gltf","mesh":0},"material":mat});
        let mut entities=Vec::new();
        if let Some(name)=first_normal {
            let mut writer=material.clone();
            writer["normal_texture"]=json!(name);
            writer["metallic_roughness_texture"]=json!("low.png");
            writer["opacity_texture"]=json!("low.png");
            entities.push(panel(1,writer));
        }
        entities.push(panel(2,material));
        let project = json!({"schema":2,"name":"blinn","content_revision":"1","canvas":[96,96],"assets":"assets",
            "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"blinn","systems":{"entities":entities}}]});
        let file = path.join("project.json");
        std::fs::write(&file, serde_json::to_vec(&project).unwrap()).unwrap();
        let mut rt = Runtime::load(&file, &path.join("state")).unwrap();
        let light = sun.then(|| json!({"direction":[0,0,-1],"intensity":1,"shadows":false}));
        let batch: crysirror_scene::ServiceBatch = serde_json::from_value(json!({"world":[
            {"op":"set_camera","camera":{"eye":[0,0,3],"target":[0,0,0],"up":[0,1,0],"fov_y_degrees":45,"near":0.05,"far":50}},
            {"op":"set_environment","environment":{"sun":light,"intensity":0,"show_sky":false,"bloom":0,"ambient_occlusion":0,"temporal_aa":false}}]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(), &batch).unwrap();
        rt.tick(0, InputFrame::default()).unwrap();
        let mut renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
        renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
        renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap().get_pixel(48, 48).0[0]
    };
    let shot = |sun,height,side,top| normal_shot(sun,height,side,top,"n-flat.png",None);
    for sun in [true, false] {
        let off = shot(sun, "low.png", "high.png", "low.png");
        let mixed = shot(sun, "center.png", "high.png", "low.png");
        let upper = shot(sun, "low.png", "low.png", "high.png");
        let quarter = shot(sun, "shifted.png","high.png","low.png");
        let full = shot(sun,"high.png","high.png","low.png");
        let inv = shot(sun,"center.png","low.png","high.png");
        assert!(off < 8 && quarter > off + 8 && mixed > quarter + 8 && upper > mixed + 8 && full.abs_diff(upper)<3 && mixed.abs_diff(inv)<3,
            "sun={sun} disabled={off} quarter={quarter} half={mixed} inverse half={inv} full={full} upper={upper}");
    }
    // Original FP35 leaves the composed T12 direction unnormalised. With
    // T·N=0.6, the negative-X map gives |T12|²≈0.4; FP34 therefore
    // reuses N. The positive-X map gives ≈1.6 and must remain perturbed.
    let spec = |name| normal_shot(true, "high.png","high.png","high.png",name,None);
    let (flat,against,with) = (spec("n-flat.png"),spec("n-against.png"),spec("n-with.png"));
    assert!(flat.abs_diff(against)<=3 && with+15<against,"flat={flat}, against={against}, with={with}");
    // Two exactly coplanar draws. First writer wins the strict depth prepass;
    // second colour draw wins LEQUAL. A forward recalculation would incorrectly
    // produce the receiver's alone result for both of these inversions.
    let split=|writer,reader|normal_shot(true,"high.png","high.png","high.png",reader,Some(writer));
    let (mapped,canonical)=(split("n-with.png","n-flat.png"),split("n-flat.png","n-with.png"));
    eprintln!("layered screen normal: solo flat={flat}, accepted={with}, rejected={against}; split mapped={mapped} flat={canonical}");
    assert!(mapped.abs_diff(with)<4 && canonical.abs_diff(flat)<4 && mapped+15<canonical,
        "split writer/receiver got {mapped}/{canonical}; expected {with}/{flat}");
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn local_point_and_spot_shadows_darken_only_occluded_floor() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let shot = |shape: serde_json::Value, shadows: bool| {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        let p = serde_json::json!({"schema":2,"name":"shadows","content_revision":"1","canvas":[320,180],"assets":"assets",
            "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"shadows","systems":{"entities":[
                {"id":1,"name":"floor","geometry":{"kind":"cube"},"transform":{"translation":[0,-0.05,0],"scale":[10,0.1,10]},"color":[230,230,230,255]},
                {"id":2,"name":"blocker","geometry":{"kind":"cube"},"transform":{"translation":[0,1.5,0],"scale":[0.8,0.1,0.8]},"color":[230,230,230,255]},
                {"id":3,"name":"lamp","transform":{"translation":[0,3,0],"rotation_degrees":[-90,0,0]},
                 "light":{"shape":shape,"intensity":20,"range":8,"shadows":shadows}}]}}]});
        std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
        let mut rt = Runtime::load(&dir.join("project.json"), &dir.join("state")).unwrap();
        let batch: crysirror_scene::ServiceBatch = serde_json::from_value(serde_json::json!({"world":[
            {"op":"set_camera","camera":{"eye":[0,7,5],"target":[0,0,0],"up":[0,1,0],"fov_y_degrees":50,"near":0.05,"far":100}},
            {"op":"set_environment","environment":{"sun":null,"intensity":0,"show_sky":false,"bloom":0,"ambient_occlusion":0,"temporal_aa":false}}]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(), &batch).unwrap();
        rt.tick(0, InputFrame::default()).unwrap();
        let mut renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
        renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
        renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap()
    };
    let view = glam::Mat4::look_at_rh(glam::Vec3::new(0., 7., 5.), glam::Vec3::ZERO, glam::Vec3::Y);
    let proj = glam::Mat4::perspective_rh(50f32.to_radians(), 320. / 180., 0.05, 100.);
    let lum = |img: &image::RgbaImage, x: f32, z: f32| {
        let c = proj * view * glam::Vec4::new(x, 0., z, 1.);
        let p = img.get_pixel(((c.x / c.w + 1.) * 160.) as u32, ((1. - c.y / c.w) * 90.) as u32).0;
        p[0] as u32 + p[1] as u32 + p[2] as u32
    };
    for (name, shape) in [
        ("point", serde_json::json!({"kind":"point"})),
        ("spot", serde_json::json!({"kind":"spot","inner_degrees":40,"outer_degrees":60})),
    ] {
        let lit = shot(shape.clone(), false);
        let shadowed = shot(shape, true);
        shadowed.save(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../dist/local-shadow-{name}.png"))).ok();
        // Under the blocker (umbra radius ≈ 0.8 m on the floor) it is dark.
        let (u_lit, u_sh) = (lum(&lit, 0.3, 0.3), lum(&shadowed, 0.3, 0.3));
        assert!(u_lit > 150 && u_sh * 4 < u_lit, "{name} umbra: lit {u_lit} shadowed {u_sh}");
        // Away from the blocker both renders agree (no acne / no leaking dark).
        let (o_lit, o_sh) = (lum(&lit, 2.0, 0.), lum(&shadowed, 2.0, 0.));
        assert!(o_lit > 30 && o_sh.abs_diff(o_lit) * 10 <= o_lit, "{name} open floor: lit {o_lit} shadowed {o_sh}");
    }
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn gaussian_view_depth_fog_is_constant_across_a_flat_wall() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let shot = |model: &str, reduced:Option<f32>| {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        let p=serde_json::json!({"schema":2,"name":"fog-depth","content_revision":"1","canvas":[160,90],"assets":"assets",
            "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"fog-depth","systems":{"entities":[
                {"id":1,"name":"wall","geometry":{"kind":"cube"},"transform":{"translation":[0,0,-10],"scale":[60,35,0.05]},"color":[0,0,0,255]}]}}]});
        std::fs::write(dir.join("project.json"),serde_json::to_vec(&p).unwrap()).unwrap();
        let mut rt=Runtime::load(&dir.join("project.json"),&dir.join("state")).unwrap();
        let batch:crysirror_scene::ServiceBatch=serde_json::from_value(serde_json::json!({"world":[
            {"op":"set_camera","camera":{"eye":[0,0,0],"target":[0,0,-1],"up":[0,1,0],"fov_y_degrees":70,"near":0.1,"far":100}},
            {"op":"set_environment","environment":{"sun":null,"ambient":[0,0,0],"intensity":0,"bloom":0,"ambient_occlusion":0,"temporal_aa":false,"tonemap":"none",
                "reduced_particle_edge":reduced,"fog":{"color":[1,0,0],"density":0.08,"height_falloff":0,"start_distance":0,"max_opacity":1,"model":model}}}]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(),&batch).unwrap();rt.tick(0,InputFrame::default()).unwrap();
        let mut renderer=Renderer::new(gpu.clone(),wgpu::TextureFormat::Rgba8UnormSrgb);
        renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
        renderer.capture(&rt.host.scene,&mut rt.assets,rt.project.canvas,rt.project.background).unwrap()
    };
    let z=shot("gaussian_view_depth",None);let radial=shot("gaussian",None);let reduced=shot("gaussian_view_depth",Some(0.1));
    let red=|img:&image::RgbaImage,x|img.get_pixel(x,45)[0];
    assert!(red(&z,80)>70 && red(&z,80).abs_diff(red(&z,12))<=2,"view Z should match across a wall");
    for x in [12,79,80,81,146] {
        let (before,after)=(red(&z,x),red(&reduced,x));
        assert!(before.abs_diff(after)<=2,"x={x}: fog must be transferred (not doubled or omitted), direct={before}, reduced={after}");
    }
    assert!(red(&radial,80).abs_diff(red(&z,80))<=2 && red(&radial,12)>red(&radial,80)+8,"radial model stays radial");
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn fog_pattern_modulates_scattered_rgb_not_visibility_or_fill() {
    use serde_json::json;
    let gpu=Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(),None)).unwrap());
    let dir=tempfile::tempdir().unwrap();let path=dir.path();std::fs::create_dir(path.join("assets")).unwrap();
    for (name,v) in [("zero",0),("one",255)] {
        image::RgbaImage::from_pixel(4,4,image::Rgba([v,v,v,255])).save(path.join(format!("assets/{name}.png"))).unwrap();
    }
    let p=json!({"schema":2,"name":"fog pattern","content_revision":"1","canvas":[128,64],"assets":"assets",
        "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"test","systems":{"entities":[
            {"id":1,"name":"far","geometry":{"kind":"cube"},"transform":{"translation":[0,0,-12],"scale":[32,16,0.05]},
             "material":{"emissive_factor":[0,0,0.2]}},
            {"id":2,"name":"near","geometry":{"kind":"cube"},"transform":{"translation":[0.9,0,-2.0],"scale":[0.5,1.5,0.05]},
             "material":{"emissive_factor":[0,0,0.2]}}]}}]});
    let f=path.join("project.json");std::fs::write(&f,serde_json::to_vec(&p).unwrap()).unwrap();
    let mut rt=Runtime::load(&f,&path.join("state")).unwrap();
    let mut renderer=Renderer::new(gpu,wgpu::TextureFormat::Rgba8UnormSrgb);
    let mut imgs=Vec::new();
    for tex in [None,Some("zero.png"),Some("one.png")] {
        let mut fog=json!({"color":[0.15,0.05,0],"density":0.13,"height_falloff":0,"start_distance":4.,"max_opacity":0.5,"model":"gaussian_view_depth"});
        if let Some(tex)=tex { fog["texture_modulation"]=json!({"texture":tex,"strength":2.0,"near_range":[7,8,9],"far_range":[11,12,13],
            "near_velocity":[0,0,0],"far_velocity":[0,0,0],"near_fade":40}); }
        let batch:crysirror_scene::ServiceBatch=serde_json::from_value(json!({"world":[
            {"op":"set_camera","camera":{"eye":[0,0,0],"target":[0,0,-1],"up":[0,1,0],"fov_y_degrees":60,"near":0.1,"far":100}},
            {"op":"set_environment","environment":{"sun":null,"ambient":[0,0,0],"intensity":0,"show_sky":false,"bloom":0,"ambient_occlusion":0,"temporal_aa":false,"tonemap":"none","fog":fog}}]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(),&batch).unwrap();rt.tick(0,InputFrame::default()).unwrap();
        renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
        imgs.push(renderer.capture(&rt.host.scene,&mut rt.assets,rt.project.canvas,rt.project.background).unwrap());
    }
    let pixels=|x|imgs.iter().map(|i|i.get_pixel(x,32).0).collect::<Vec<_>>();
    let far=pixels(52);let near=pixels(89);
    assert_eq!(far[0],far[1],"zero-valued texture must match untextured fog");
    assert!(far[2][0]>far[1][0]+20 && far[2][1]>far[1][1]+10,"{far:?}: scattered red/green increase");
    assert!(far[0][2]>24 && far[0][2].abs_diff(far[2][2])<=1,"{far:?}: surface-only blue must not be attenuated a second time");
    assert_eq!(near[0],near[2],"{near:?}: surface before fog start");
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn resolved_foreground_cube_is_not_divided_by_pi_a_second_time() {
    use serde_json::json;
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    std::fs::create_dir(path.join("assets")).unwrap();
    let mut probe = [[0f32;3];9]; probe[0] = [0.25, 0.5, 0.];
    let p = json!({"schema":2,"name":"resolved-cube","content_revision":"1","canvas":[64,64],"assets":"assets",
        "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"resolved-cube","systems":{"entities":[
            {"id":1,"name":"white diffusor","geometry":{"kind":"cube"},"color":[255,255,255,255],"diffuse_probe":probe,
             "material":{"base_color_factor":[1,1,1,1],"metallic_factor":0,"effect":{"kind":"foreground_diffuse","occluded":[1,1,1]}}}]}}]});
    let file = path.join("project.json");
    std::fs::write(&file,serde_json::to_vec(&p).unwrap()).unwrap();
    let mut rt = Runtime::load(&file,&path.join("state")).unwrap();
    let batch: crysirror_scene::ServiceBatch = serde_json::from_value(json!({"world":[
        {"op":"set_camera","camera":{"eye":[0,0,3],"target":[0,0,0],"up":[0,1,0],"fov_y_degrees":45,"near":0.05,"far":20}},
        {"op":"set_environment","environment":{"sun":null,"ambient":[0,0,0],"intensity":0,"show_sky":false,"bloom":0,"ambient_occlusion":0,"temporal_aa":false,"tonemap":"none"}}]})).unwrap();
    rt.host.engine.submit(rt.client_id("game").unwrap(),&batch).unwrap();
    rt.tick(0,InputFrame::default()).unwrap();
    let mut renderer = Renderer::new(gpu,wgpu::TextureFormat::Rgba8UnormSrgb);
    renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
    let img = renderer.capture(&rt.host.scene,&mut rt.assets,rt.project.canvas,rt.project.background).unwrap();
    // Directly resolved 0.25/0.5 linear channels, in the sRGB presentation target.
    let [r,g,b,_] = img.get_pixel(32,32).0;
    assert!(r.abs_diff(137)<=2 && g.abs_diff(188)<=2 && b<=2,"actual {r},{g},{b}");
}

#[test]
#[ignore = "requires a real wgpu adapter"]
fn injured_actor_ambient_uses_its_per_model_cube_and_preserves_controls() {
    use serde_json::json;
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    std::fs::create_dir(path.join("assets")).unwrap();
    let mut probe = [[0f32;3];9]; probe[0] = [0.25, 0.5, 0.];
    let mut p = json!({"schema":2,"name":"resolved-cube","content_revision":"1","canvas":[64,64],"assets":"assets",
        "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"resolved-cube","systems":{"entities":[
            {"id":1,"name":"white diffusor","geometry":{"kind":"cube"},"color":[255,255,255,255],"diffuse_probe":probe,
             "material":{"base_color_factor":[1,1,1,1],"metallic_factor":0,"effect":{"kind":"foreground_diffuse","occluded":[1,1,1]}}}]}}]});
    let effect=json!({"kind":"actor_contact_frost","slope":[0.1,0.8,0.,1.],"snow_in":[1,1,1],"snow_out":[0,0,0],"diffuse":[1,-1,1],"per_model_ambient":true});
    let e=&mut p["clients"][0]["systems"]["entities"][0];e["material"]["effect"]=effect;
    e["material"]["specular_factor"]=json!(0.);
    let file = path.join("project.json");
    std::fs::write(&file,serde_json::to_vec(&p).unwrap()).unwrap();
    let mut rt = Runtime::load(&file,&path.join("state")).unwrap();
    let batch: crysirror_scene::ServiceBatch = serde_json::from_value(json!({"world":[
        {"op":"set_camera","camera":{"eye":[0,0,3],"target":[0,0,0],"up":[0,1,0],"fov_y_degrees":45,"near":0.05,"far":20}},
        {"op":"set_environment","environment":{"sun":null,"ambient":[0,0,0],"intensity":0,"show_sky":false,"bloom":0,"ambient_occlusion":0,"temporal_aa":false,"tonemap":"none"}}]})).unwrap();
    rt.host.engine.submit(rt.client_id("game").unwrap(),&batch).unwrap();
    rt.tick(0,InputFrame::default()).unwrap();
    let mut renderer = Renderer::new(gpu.clone(),wgpu::TextureFormat::Rgba8UnormSrgb);
    renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
    let img = renderer.capture(&rt.host.scene,&mut rt.assets,rt.project.canvas,rt.project.background).unwrap();
    // Directly resolved 0.25/0.5 linear channels, in the sRGB presentation target.
    let [r,g,b,_] = img.get_pixel(32,32).0;
    assert!(r.abs_diff(137)<=2 && g.abs_diff(188)<=2 && b<=2,"actor got {r},{g},{b}");
    // Remove the specific model's received data; scene supplies zero ambient.
    let q:crysirror_scene::ServiceBatch=serde_json::from_value(json!({"world":[{"op":"set_diffuse_probe","id":1,"probe":null}]})).unwrap();
    rt.host.engine.submit(rt.client_id("game").unwrap(),&q).unwrap();
    rt.tick(0,InputFrame::default()).unwrap();
    renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
    let off=renderer.capture(&rt.host.scene,&mut rt.assets,rt.project.canvas,rt.project.background).unwrap();
    let [rr,gg,bb,_]=off.get_pixel(32,32).0;
    assert!(rr<=2 && gg<=2 && bb<=2,"no model probe got {rr},{gg},{bb}");
    eprintln!("actor T6: received {r},{g},{b} vs disconnected {rr},{gg},{bb}");
}

#[test]
#[ignore = "requires a real GPU; verifies both independent directional-light paths"]
fn legacy_material_light_database_is_not_the_generic_sun() {
    use serde_json::json;
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu,wgpu::TextureFormat::Rgba8UnormSrgb);
    for family in [0,1,2] {
        let dir=tempfile::tempdir().unwrap(); let path=dir.path();
        std::fs::create_dir(path.join("assets")).unwrap();
        let mut mat=json!({"base_color_factor":[1,1,1,1],"metallic_factor":0,"roughness_factor":1});
        if family==1 {mat["effect"]=json!({"kind":"foreground_diffuse","occluded":[1,1,1]});}
        if family==2 {mat["effect"]=json!({"kind":"baked_vertex_irradiance","intensity":0,"resolved_diffuse":true,"back_transmission":[0.75,0.75,0.75,1]});}
        let p=json!({"schema":2,"name":"key-consumer","content_revision":"1","canvas":[64,64],"assets":"assets",
            "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"key-consumer","systems":{"entities":[
                {"id":1,"name":"diffusor","geometry":{"kind":"cube"},"color":[255,255,255,255],"material":mat}]}}]});
        let f=path.join("project.json");std::fs::write(&f,serde_json::to_vec(&p).unwrap()).unwrap();
        let mut rt=Runtime::load(&f,&path.join("state")).unwrap();
        let mut pixels=Vec::new();
        for override_key in [serde_json::Value::Null,json!([0.25,0.5,0])] {
            let batch:crysirror_scene::ServiceBatch=serde_json::from_value(json!({"world":[
              {"op":"set_camera","camera":{"eye":[0,0,3],"target":[0,0,0],"up":[0,1,0],"fov_y_degrees":45,"near":0.05,"far":20}},
              {"op":"set_environment","environment":{"sun":{"direction":[0,0,-1],"intensity":1,"color":[0.5,0.25,0],"shadows":false},
                "material_directional_radiance":override_key,"ambient":[0,0,0],"intensity":0,"show_sky":false,"bloom":0,"ambient_occlusion":0,"temporal_aa":false,"tonemap":"none"}}]})).unwrap();
            rt.host.engine.submit(rt.client_id("game").unwrap(),&batch).unwrap();rt.tick(0,InputFrame::default()).unwrap();
            renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
            let img=renderer.capture(&rt.host.scene,&mut rt.assets,rt.project.canvas,rt.project.background).unwrap();
            pixels.push(img.get_pixel(32,32).0);
        }
        assert!(pixels[0][0]>pixels[0][1],"{pixels:?}: original generic sun is redder");
        if family!=0 { assert!(pixels[1][0].abs_diff(137)<=2 && pixels[1][1].abs_diff(188)<=2,"{pixels:?}: original material buffer is greener"); }
        else { assert_eq!(pixels[0],pixels[1],"regular PBR must ignore the alternate colour"); }
    }
}

#[test]
#[ignore = "requires a real GPU; verifies the recovered native single-point response"]
fn depth_of_field_matches_sharp_and_authored_far_point() {
    use serde_json::json;
    let gpu=Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(),None)).unwrap());
    let tmp=tempfile::tempdir().unwrap();let path=tmp.path();std::fs::create_dir(path.join("assets")).unwrap();
    let p=json!({"schema":2,"name":"camera optics","content_revision":"1","canvas":[64,64],"assets":"assets",
        "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"point","systems":{"entities":[
            {"id":1,"name":"black screen","geometry":{"kind":"cube"},"transform":{"translation":[0,0,-25.02],"scale":[80,80,0.01]},
             "material":{"unlit":true,"base_color_factor":[0,0,0,1]}},
            {"id":2,"name":"single pixel","geometry":{"kind":"cube"},"transform":{"translation":[0.5,-0.5,-25.0],"scale":[1,1,0.01]},
             "material":{"unlit":true,"base_color_factor":[1,1,1,1]}}
        ]}}]});
    let input=path.join("project.json");std::fs::write(&input,serde_json::to_vec(&p).unwrap()).unwrap();
    let mut rt=Runtime::load(&input,&path.join("state")).unwrap();
    let mut renderer=Renderer::new(gpu,wgpu::TextureFormat::Rgba8UnormSrgb);
    let kernel=std::array::from_fn::<_,9,_>(|i|(9-i) as f32/9.);
    for (depth, thin) in [(7.0,false),(15.0,false),(25.0,false),
        (7.0,true),(8.0,true),(14.0,true),(25.0,true),(70.0,true),(1.0,true)] {
        let optics=if thin {
            json!({"thin_lens":[7.,2.86806,10.]})
        } else {
            json!({"depth_of_field":{"distances":[2,4.09781,10,21],"strengths":[1,0.55],"kernel":kernel}})
        };
        let cam_z=depth-25.0;
        let mut batch=json!({"world":[
            {"op":"set_camera","camera":{"eye":[0,0,cam_z],"target":[0,0,cam_z-1.0],"up":[0,1,0],"near":0.1,"far":100,"fov_y_degrees":60,"orthographic":[-32,32,32,-32]}},
            {"op":"set_environment","environment":{"sun":null,"ambient":[0,0,0],"intensity":0,"show_sky":false,"bloom":0,
                "ambient_occlusion":0,"raster_quality":{"samples":1},"temporal_aa":false,"tonemap":"none",
            }}
        ]});
        batch["world"][1]["environment"].as_object_mut().unwrap().extend(optics.as_object().unwrap().clone());
        let b:crysirror_scene::ServiceBatch=serde_json::from_value(batch).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(),&b).unwrap();rt.tick(0,InputFrame::default()).unwrap();
        renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
        let image=renderer.capture(&rt.host.scene,&mut rt.assets,rt.project.canvas,rt.project.background).unwrap();
        let linear=|x:u32,y:u32|{let v=image.get_pixel(x,y)[0]as f32/255.;if v<=0.04045 {v/12.92}else{((v+0.055)/1.055).powf(2.4)}};
        let mid=linear(32,32);let spread=(0..64).filter(|&x|linear(x,32)>0.0005).count();
        if thin {
            // At depth 70 the 2.58 px radius includes fractional coverage
            // at +/-3. At depth 25 the 2.06 px disk blends below 8-bit precision.
            let n=if depth==1. || depth==70. {7} else {1};
            eprintln!("thin lens depth={depth} center={mid} footprint={spread}");
            assert_eq!(spread,n);
            if depth==1. {assert!(mid<0.5);}
            else if depth==70. {assert!((0.78..0.85).contains(&mid));}
            else {assert!(mid>0.99);}
            continue;
        }
        let (expected,n)=if depth<10. {(1.,1)}else if depth<20. {(0.18368,5)}else{(0.04066,9)};
        assert!((mid-expected).abs()<0.006 && spread==n,"depth={depth} center={mid} footprint={spread}, expected {expected} / {n}");
        assert!((linear(32-1,32)-linear(32+1,32)).abs()<0.004);
    }
}

#[test]
#[ignore = "requires a real GPU, verifies original colored cube is masked and not emissive"]
fn placed_cube_blinn_respects_illumination_and_green_mask() {
    use serde_json::json;
    let gpu=Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(),None)).unwrap());
    let mut renderer=Renderer::new(gpu,wgpu::TextureFormat::Rgba8UnormSrgb);
    let shot=|renderer:&mut Renderer,mask:u8,lit:bool| {
        let tmp=tempfile::tempdir().unwrap();let dir=tmp.path();let assets=dir.join("assets");std::fs::create_dir(&assets).unwrap();
        image::RgbaImage::from_pixel(24,16,image::Rgba([0,255,0,255])).save(assets.join("cube.png")).unwrap();
        let mask_name=format!("mask-{mask}.png");
        image::RgbaImage::from_pixel(4,4,image::Rgba([255,mask,255,255])).save(assets.join(&mask_name)).unwrap();
        let mat=json!({"base_color_factor":[0,0,0,1],"metallic_factor":0,"roughness_factor":1,
            "emissive_texture":"cube.png","metallic_roughness_texture":mask_name,"effect":{"kind":"placed_cube_blinn","tint":[1,1,1],"scale":0,"exponent":16,"metalness":0,"cube_scale":1}});
        let project=json!({"schema":2,"name":"placedcube","content_revision":"1","canvas":[64,64],"assets":"assets",
            "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"placedcube","systems":{"entities":[
            {"id":1,"name":"surface","geometry":{"kind":"cube"},"color":[255,255,255,255],"material":mat}]}}]});
        let p=dir.join("project.json");std::fs::write(&p,serde_json::to_vec(&project).unwrap()).unwrap();
        let mut rt=Runtime::load(&p,&dir.join("state")).unwrap();
        let key=if lit {0.2}else{0.};
        let b:crysirror_scene::ServiceBatch=serde_json::from_value(json!({"world":[
            {"op":"set_camera","camera":{"eye":[0,0,3],"target":[0,0,0],"up":[0,1,0],"near":0.05,"far":20,"fov_y_degrees":45}},
            {"op":"set_environment","environment":{"sun":{"direction":[0,0,-1],"intensity":1,"color":[1,1,1],"shadows":false},"baked_vertex_scale":0,
                "material_directional_radiance":[key,key,key],"ambient":[0,0,0],"intensity":0,"show_sky":false,"bloom":0,"ambient_occlusion":0,"temporal_aa":false,"tonemap":"none"}}]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(),&b).unwrap();rt.tick(0,InputFrame::default()).unwrap();
        renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
        renderer.capture(&rt.host.scene,&mut rt.assets,rt.project.canvas,rt.project.background).unwrap().get_pixel(32,32).0
    };
    let a=shot(&mut renderer,0,true);let b=shot(&mut renderer,255,true);let c=shot(&mut renderer,255,false);
    assert!(b[1] as i32-a[1] as i32>25 && b[0].abs_diff(a[0])<=2 && b[2].abs_diff(a[2])<=2,"green mask gates the green cubemap {a:?} {b:?}");
    assert!(c[1].abs_diff(c[0])<=2 && c[0].abs_diff(c[2])<=2,"cube must not glow without incident light {c:?}");
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn height_fog_and_auto_exposure_reach_pixels() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let shot = |env: serde_json::Value| {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        let p = serde_json::json!({"schema":2,"name":"atmo","content_revision":"1","canvas":[160,90],"assets":"assets",
            "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"atmo","systems":{"entities":[
                {"id":1,"name":"ground","geometry":{"kind":"cube"},"transform":{"translation":[0,-0.05,-100],"scale":[400,0.1,400]},"color":[128,128,128,255]}]}}]});
        std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
        let mut rt = Runtime::load(&dir.join("project.json"), &dir.join("state")).unwrap();
        let batch: crysirror_scene::ServiceBatch = serde_json::from_value(serde_json::json!({"world":[
            {"op":"set_camera","camera":{"eye":[0,2,0],"target":[0,1.6,-10],"up":[0,1,0],"fov_y_degrees":60,"near":0.05,"far":500}},
            {"op":"set_environment","environment":env}]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(), &batch).unwrap();
        rt.tick(0, InputFrame::default()).unwrap();
        let mut renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
        renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
        renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap()
    };
    let base = serde_json::json!({"sun":{"direction":[0.2,-1,0.3],"intensity":3,"shadows":false},"intensity":0.3,"bloom":0,"ambient_occlusion":0,"temporal_aa":false,"tonemap":"none"});
    let mut fogged = base.clone();
    fogged["fog"] = serde_json::json!({"color":[1,0,0],"density":0.2,"height_falloff":0.05,"max_opacity":1});
    let clear = shot(base.clone());
    let fog = shot(fogged);
    fog.save(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/fog-test.png")).ok();
    let px = |i: &image::RgbaImage, x, y| i.get_pixel(x, y).0;
    // Near ground (bottom rows, ~2.5 m away) barely changes; the horizon turns red.
    let (near_c, near_f) = (px(&clear, 80, 88), px(&fog, 80, 88));
    assert!(near_f[1].abs_diff(near_c[1]) < 70, "near {near_c:?} vs {near_f:?}");
    let far = px(&fog, 80, 47);
    assert!(far[0] > 200 && far[1] < 60 && far[2] < 60, "fogged horizon {far:?}");
    // Auto exposure brings a 1/64-brightness scene back toward middle gray.
    let mut dim = base.clone();
    dim["sun"]["intensity"] = serde_json::json!(3.0 / 64.0);
    dim["intensity"] = serde_json::json!(0.3 / 64.0);
    let mean = |i: &image::RgbaImage| i.pixels().map(|p| p.0[1] as u64).sum::<u64>() / (160 * 90);
    let dark = mean(&shot(dim.clone()));
    dim["auto_exposure"] = serde_json::json!({});
    let adapted = mean(&shot(dim));
    assert!(dark < 20 && adapted > 60, "auto exposure: fixed {dark} adapted {adapted}");
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn siglus_style_layer_filters_match_reference_arithmetic() {
    use crysirror_scene::layer::{LayerSpec, LayerSystem};
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    // Inverting tone curve, a white mask with half alpha, and a left-red/right-blue image.
    image::RgbaImage::from_fn(256, 1, |x, _| image::Rgba([255 - x as u8, 255 - x as u8, 255 - x as u8, 255])).save(dir.join("assets/curve.png")).unwrap();
    image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 255, 255, 128])).save(dir.join("assets/mask.png")).unwrap();
    image::RgbaImage::from_fn(16, 16, |x, _| if x < 8 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) }).save(dir.join("assets/split.png")).unwrap();
    let p = serde_json::json!({"schema":2,"name":"filters","content_revision":"1","canvas":[256,32],"assets":"assets",
        "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"filters"}]});
    std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
    let mut rt = Runtime::load(&dir.join("project.json"), &dir.join("state")).unwrap();
    rt.tick(0, InputFrame::default()).unwrap();
    let client = rt.client_id("game").unwrap();
    let base = [128u8, 64, 32, 255];
    let filters = [
        serde_json::json!({"mono":1}),
        serde_json::json!({"invert":1}),
        serde_json::json!({"bright":0.2}),
        serde_json::json!({"dark":0.1}),
        serde_json::json!({"color_rate":0.5,"color":[0,0,1]}),
        serde_json::json!({"add":[0.1,0,-0.1]}),
        serde_json::json!({"tone_curve":{"asset":"curve.png"}}),
        serde_json::json!({"mask":{"asset":"mask.png","gray_alpha":true}}),
    ];
    let mut layers: Vec<LayerSpec> = filters
        .iter()
        .enumerate()
        .map(|(i, f)| serde_json::from_value(serde_json::json!({"id":i,"rect":[i*20,0,16,16],"paint":{"kind":"solid","color":base},"filter":f})).unwrap())
        .collect();
    // Threshold fade measures the texture sample (as Siglus `sample_shimi`):
    // red (luma 0.299) stays, blue (0.115) fades to the background.
    layers.push(serde_json::from_value(serde_json::json!({"id":21,"rect":[160,0,32,32],"paint":{"kind":"image","asset":"split.png"},
        "filter":{"distortion":{"kind":"threshold_fade","fade":0,"threshold":0.2}}})).unwrap());
    // Mosaic with one cell spanning the whole image: every pixel takes the top-left (red) sample.
    layers.push(serde_json::from_value(serde_json::json!({"id":20,"rect":[200,0,32,32],"paint":{"kind":"image","asset":"split.png"},
        "filter":{"distortion":{"kind":"mosaic","cut":1.0}}})).unwrap());
    let mut system = LayerSystem::default();
    system.install(client, &layers).unwrap();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    renderer.set_engine_frame(system.frame([256, 32]).unwrap()).unwrap();
    let bg = [20u8, 40, 60, 255];
    let img = renderer.capture(&rt.host.scene, &mut rt.assets, [256, 32], bg).unwrap();
    img.save(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/layer-filters-test.png")).ok();
    let g = |v: u8| v as f32 / 255.;
    let y = 0.2989 * g(128) + 0.5886 * g(64) + 0.1145 * g(32);
    let px = |v: [f32; 3]| v.map(|c| (c.clamp(0., 1.) * 255.).round() as u8);
    let expected = [
        px([y, y, y]),
        px([1. - g(128), 1. - g(64), 1. - g(32)]),
        px([g(128) + 0.2, g(64) + 0.2, g(32) + 0.2]),
        px([g(128) - 0.1, g(64) - 0.1, g(32) - 0.1]),
        px([g(128) * 0.5, g(64) * 0.5, g(32) * 0.5 + 0.5]),
        px([g(128) + 0.1, g(64), g(32) - 0.1]),
        px([1. - g(128), 1. - g(64), 1. - g(32)]),
    ];
    for (i, e) in expected.iter().enumerate() {
        let a = img.get_pixel(i as u32 * 20 + 8, 8).0;
        for c in 0..3 {
            assert!(a[c].abs_diff(e[c]) <= 3, "filter {i} ({}): actual {a:?} expected {e:?}", filters[i]);
        }
    }
    // Gray-as-alpha: the final gray becomes coverage (mask alpha is replaced).
    let linear = crysirror_wgpu::geometry::linear;
    let enc = |v: f32| (if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1. / 2.4) - 0.055 } * 255.).round() as u8;
    let a = img.get_pixel(7 * 20 + 8, 8).0;
    for c in 0..3 {
        let e = enc(linear(base[c]) * y + linear(bg[c]) * (1. - y));
        assert!(a[c].abs_diff(e) <= 3, "gray alpha channel {c}: {a:?} vs {e}");
    }
    let red = img.get_pixel(160 + 4, 16).0;
    assert!(red[0] > 240 && red[2] < 10, "threshold keeps red {red:?}");
    assert_eq!(img.get_pixel(160 + 28, 16).0, bg, "threshold fades blue");
    // Mosaic cell = whole image → right half shows the top-left red, not blue.
    let m = img.get_pixel(200 + 28, 16).0;
    assert!(m[0] > 240 && m[2] < 10, "mosaic {m:?}");
}

#[test]
#[ignore = "requires a real wgpu adapter or Mesa software Vulkan"]
fn screen_transitions_compose_old_and_new_frames_with_siglus_arithmetic() {
    use crysirror_scene::ServiceBatch;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    // Left half black, right half white: white reveals first.
    image::RgbaImage::from_fn(8, 8, |x, _| if x < 4 { image::Rgba([0, 0, 0, 255]) } else { image::Rgba([255; 4]) })
        .save(dir.join("assets/halves.png"))
        .unwrap();
    let p = serde_json::json!({"schema":2,"name":"wipes","content_revision":"1","canvas":[64,32],"assets":"assets",
        "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"wipes"}]});
    std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let bg = [0u8, 0, 0, 255];
    let run = |effect: serde_json::Value, elapsed: u64| {
        let mut rt = Runtime::load(&dir.join("project.json"), &dir.join(format!("state-{elapsed}-{}", effect["kind"]))).unwrap();
        rt.tick(0, InputFrame::default()).unwrap();
        let client = rt.client_id("game").unwrap();
        let put = |color: [u8; 4]| serde_json::json!({"op":"put","layer":{"id":1,"rect":[0,0,64,32],"paint":{"kind":"solid","color":color}}});
        let submit = |rt: &mut Runtime, ops: serde_json::Value| {
            let batch: ServiceBatch = serde_json::from_value(serde_json::json!({ "layers": ops })).unwrap();
            rt.host.engine.submit(client, &batch).unwrap();
        };
        let mut renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
        submit(&mut rt, serde_json::json!([put([255, 0, 0, 255])]));
        renderer.set_engine_frame(rt.host.engine.frame([64, 32]).unwrap()).unwrap();
        renderer.set_transition(rt.render_transition().unwrap()).unwrap();
        let old = renderer.capture(&rt.host.scene, &mut rt.assets, [64, 32], bg).unwrap();
        assert_eq!(old.get_pixel(32, 16).0, [255, 0, 0, 255]);
        submit(&mut rt, serde_json::json!([put([0, 0, 255, 255]), {"op":"transition","transition":{"effect":effect,"duration_ms":1000}}]));
        rt.tick(elapsed, InputFrame::default()).unwrap();
        renderer.set_engine_frame(rt.host.engine.frame([64, 32]).unwrap()).unwrap();
        renderer.set_transition(rt.render_transition().unwrap()).unwrap();
        renderer.capture(&rt.host.scene, &mut rt.assets, [64, 32], bg).unwrap()
    };
    // Crossfade midpoint blends gamma-encoded bytes (Siglus), not linear light.
    let img = run(serde_json::json!({"kind":"crossfade"}), 500);
    img.save(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/transition-crossfade-test.png")).ok();
    let c = img.get_pixel(32, 16).0;
    assert!(c[0].abs_diff(128) <= 2 && c[1] <= 2 && c[2].abs_diff(128) <= 2, "gamma-space crossfade {c:?}");
    // Hard-edged image mask at 50%: white half shows the new scene, black half the old.
    let img = run(serde_json::json!({"kind":"mask","asset":"halves.png"}), 500);
    assert_eq!(img.get_pixel(8, 16).0, [255, 0, 0, 255], "black mask still old");
    assert_eq!(img.get_pixel(56, 16).0, [0, 0, 255, 255], "white mask already new");
    // Generated Siglus pattern mask (type 5, original wipe_mask generator).
    let img = run(serde_json::json!({"kind":"siglus","code":5}), 500);
    img.save(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/transition-pattern-test.png")).ok();
    let reds = img.pixels().filter(|p| p.0[0] > 200 && p.0[2] < 50).count();
    let blues = img.pixels().filter(|p| p.0[2] > 200 && p.0[0] < 50).count();
    assert!(reds > 64 && blues > 64, "pattern mid-wipe shows both scenes: {reds} red / {blues} blue");
    // Finished transitions are removed and present the new frame directly.
    let img = run(serde_json::json!({"kind":"crossfade"}), 1000);
    assert_eq!(img.get_pixel(32, 16).0, [0, 0, 255, 255]);
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn screen_space_reflections_show_the_object_in_a_mirror_floor() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let shot = |env: serde_json::Value| {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        let p = serde_json::json!({"schema":2,"name":"ssr","content_revision":"1","canvas":[160,90],"assets":"assets",
            "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"ssr","systems":{"entities":[
                {"id":1,"name":"mirror","geometry":{"kind":"cube"},"transform":{"translation":[0,-0.05,-10],"scale":[40,0.1,40]},
                 "material":{"base_color_factor":[1,1,1,1],"metallic_factor":1,"roughness_factor":0.02}},
                {"id":2,"name":"red","geometry":{"kind":"cube"},"transform":{"translation":[0,1,-6],"scale":[2,2,0.5]},
                 "material":{"base_color_factor":[1,0,0,1],"unlit":true}}]}}]});
        std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
        let mut rt = Runtime::load(&dir.join("project.json"), &dir.join("state")).unwrap();
        let batch: crysirror_scene::ServiceBatch = serde_json::from_value(serde_json::json!({"world":[
            {"op":"set_camera","camera":{"eye":[0,1,0],"target":[0,0.6,-10],"up":[0,1,0],"fov_y_degrees":60,"near":0.05,"far":200}},
            {"op":"set_environment","environment":env}]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(), &batch).unwrap();
        rt.tick(0, InputFrame::default()).unwrap();
        let mut renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
        renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
        renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap()
    };
    let base = serde_json::json!({"sun":{"direction":[0.2,-1,0.3],"intensity":0,"shadows":false},"intensity":1,"bloom":0,
        "ambient_occlusion":0,"temporal_aa":false,"tonemap":"none"});
    let mut with = base.clone();
    with["reflections"] = serde_json::json!({});
    let off = shot(base);
    let on = shot(with);
    on.save(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/ssr-test.png")).ok();
    off.save(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/ssr-off-test.png")).ok();
    let px = |i: &image::RgbaImage, x, y| i.get_pixel(x, y).0;
    // The floor point mirroring the box center (~3 m ahead) turns red only with SSR.
    let (a, b) = (px(&off, 80, 67), px(&on, 80, 67));
    assert!(b[0] > 150 && b[0] as i32 > b[1] as i32 + 80 && b[0] as i32 > b[2] as i32 + 80, "SSR reflection {b:?} (off {a:?})");
    assert!((a[0] as i32) < a[2] as i32 + 40, "environment-only mirror is not red {a:?}");
    // Floor beside the box keeps the environment reflection (no false hits).
    let (c, d) = (px(&off, 8, 86), px(&on, 8, 86));
    for k in 0..3 {
        assert!(c[k].abs_diff(d[k]) <= 12, "side floor {c:?} vs {d:?}");
    }
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn box_reflection_probes_capture_offscreen_walls_in_the_right_directions() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let shot = |target: [f32; 3], probe: bool| {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        let wall = |id: u32, t: [f32; 3], s: [f32; 3], c: [f32; 4]| serde_json::json!({"id":id,"name":format!("wall{id}"),"geometry":{"kind":"cube"},
            "transform":{"translation":t,"scale":s},"material":{"base_color_factor":c,"unlit":true}});
        let mut entities = vec![
            serde_json::json!({"id":1,"name":"mirror","geometry":{"kind":"cube"},"transform":{"translation":[0,-0.05,0],"scale":[16,0.1,16]},
                "material":{"base_color_factor":[1,1,1,1],"metallic_factor":1,"roughness_factor":0.05}}),
            wall(2, [0., 5., -8.1], [16., 10., 0.2], [1., 0., 0., 1.]),
            wall(3, [-8.1, 5., 0.], [0.2, 10., 16.], [0., 1., 0., 1.]),
            wall(4, [8.1, 5., 0.], [0.2, 10., 16.], [0., 0., 1., 1.]),
        ];
        if probe {
            entities.push(serde_json::json!({"id":5,"name":"probe","transform":{"translation":[0,4,0]},
                "reflection_probe":{"extent":[8,6,8],"blend_distance":0.5}}));
        }
        let p = serde_json::json!({"schema":2,"name":"probe","content_revision":"1","canvas":[160,90],"assets":"assets",
            "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"probe","systems":{"entities":entities}}]});
        std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
        let mut rt = Runtime::load(&dir.join("project.json"), &dir.join("state")).unwrap();
        let batch: crysirror_scene::ServiceBatch = serde_json::from_value(serde_json::json!({"world":[
            {"op":"set_camera","camera":{"eye":[0,2,0],"target":target,"up":[0,1,0],"fov_y_degrees":60,"near":0.05,"far":200}},
            {"op":"set_environment","environment":{"sun":{"direction":[0.2,-1,0.3],"intensity":0,"shadows":false},"intensity":1,"bloom":0,
                "ambient_occlusion":0,"temporal_aa":false,"tonemap":"none"}}]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(), &batch).unwrap();
        rt.tick(0, InputFrame::default()).unwrap();
        let mut renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
        renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
        renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap()
    };
    // Each camera looks steeply down at the mirror toward one wall; the walls
    // themselves are off-screen, so only the capture can reflect them.
    for (target, channel, name) in [([0., 0., -1.5], 0, "front/red"), ([-1.5, 0., 0.], 1, "left/green"), ([1.5, 0., 0.], 2, "right/blue")] {
        let without = shot(target, false);
        let with = shot(target, true);
        with.save(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../dist/probe-test-{channel}.png"))).ok();
        let c = with.get_pixel(80, 45).0;
        let o = without.get_pixel(80, 45).0;
        let dominant = (0..3).filter(|k| *k != channel).all(|k| c[channel] as i32 > c[k] as i32 + 60);
        assert!(dominant && c[channel] > 120, "{name}: probe reflection {c:?} (sky only {o:?})");
        let sky_dominant = (0..3).filter(|k| *k != channel).all(|k| o[channel] as i32 > o[k] as i32 + 60);
        assert!(!sky_dominant, "{name}: environment-only mirror must not show the wall {o:?}");
        // The walls are not directly visible.
        assert!(without.pixels().all(|p| !(0..3).filter(|k| *k != channel).all(|k| p.0[channel] as i32 > p.0[k] as i32 + 100)), "{name}: wall on screen");
    }
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn authored_equirect_probe_without_parallax_uses_the_prefilter_direction_convention() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    // Flat RGBE: red around the -Z direction (u≈0.25, upper hemisphere), blue elsewhere.
    let (w, h) = (128u32, 64u32);
    let mut hdr = format!("#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y {h} +X {w}\n").into_bytes();
    for y in 0..h {
        for x in 0..w {
            let (u, v) = ((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
            let red = (0.12..0.38).contains(&u) && v < 0.5;
            hdr.extend_from_slice(if red { &[128, 0, 0, 129] } else { &[0, 0, 128, 129] });
        }
    }
    std::fs::write(dir.join("assets/env.hdr"), hdr).unwrap();
    let shot = |target: [f32; 3]| {
        let p = serde_json::json!({"schema":2,"name":"authored","content_revision":"1","canvas":[160,90],"assets":"assets",
            "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"authored","systems":{"entities":[
                {"id":1,"name":"mirror","geometry":{"kind":"cube"},"transform":{"translation":[0,-0.05,0],"scale":[40,0.1,40]},
                 "material":{"base_color_factor":[1,1,1,1],"metallic_factor":1,"roughness_factor":0.05}},
                {"id":2,"name":"probe","transform":{"translation":[0,0,0]},
                 "reflection_probe":{"extent":[100,100,100],"source":"env.hdr","parallax":false}}]}}]});
        std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
        let mut rt = Runtime::load(&dir.join("project.json"), &dir.join(format!("state{}", target[0]))).unwrap();
        let batch: crysirror_scene::ServiceBatch = serde_json::from_value(serde_json::json!({"world":[
            {"op":"set_camera","camera":{"eye":[0,2,0],"target":target,"up":[0,1,0],"fov_y_degrees":60,"near":0.05,"far":200}},
            {"op":"set_environment","environment":{"sun":{"direction":[0.2,-1,0.3],"intensity":0,"shadows":false},"intensity":1,"bloom":0,
                "ambient_occlusion":0,"temporal_aa":false,"tonemap":"none","show_sky":false}}]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(), &batch).unwrap();
        rt.tick(0, InputFrame::default()).unwrap();
        let mut renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
        renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
        renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap()
    };
    let toward_minus_z = shot([0., 0., -1.5]).get_pixel(80, 45).0;
    let toward_plus_x = shot([1.5, 0., 0.]).get_pixel(80, 45).0;
    assert!(toward_minus_z[0] > 150 && toward_minus_z[2] < 60, "-Z reflection {toward_minus_z:?}");
    assert!(toward_plus_x[2] > 150 && toward_plus_x[0] < 60, "+X reflection {toward_plus_x:?}");
}

/// A dense UV sphere glTF (positions, normals, UVs, u32 indices) in `dir`.
fn write_sphere_gltf(dir: &Path, rings: u32, segments: u32) -> usize {
    let mut pos = Vec::new();
    let mut idx: Vec<u32> = Vec::new();
    for r in 0..=rings {
        let th = std::f32::consts::PI * r as f32 / rings as f32;
        for s in 0..=segments {
            let ph = std::f32::consts::TAU * s as f32 / segments as f32;
            pos.push([th.sin() * ph.cos(), th.cos(), th.sin() * ph.sin()]);
        }
    }
    let at = |r: u32, s: u32| r * (segments + 1) + s;
    for r in 0..rings {
        for s in 0..segments {
            idx.extend([at(r, s), at(r, s + 1), at(r + 1, s), at(r, s + 1), at(r + 1, s + 1), at(r + 1, s)]);
        }
    }
    let mut bin = Vec::new();
    for p in &pos {
        for c in p {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    for p in &pos {
        for c in p {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    let nv = pos.len();
    for i in &idx {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    std::fs::write(dir.join("sphere.bin"), &bin).unwrap();
    let g = serde_json::json!({
        "asset":{"version":"2.0"},
        "buffers":[{"uri":"sphere.bin","byteLength":bin.len()}],
        "bufferViews":[
            {"buffer":0,"byteOffset":0,"byteLength":nv*12},
            {"buffer":0,"byteOffset":nv*12,"byteLength":nv*12},
            {"buffer":0,"byteOffset":nv*24,"byteLength":idx.len()*4}],
        "accessors":[
            {"bufferView":0,"componentType":5126,"count":nv,"type":"VEC3","min":[-1,-1,-1],"max":[1,1,1]},
            {"bufferView":1,"componentType":5126,"count":nv,"type":"VEC3"},
            {"bufferView":2,"componentType":5125,"count":idx.len(),"type":"SCALAR"}],
        "materials":[{"pbrMetallicRoughness":{"baseColorFactor":[0.8,0.3,0.2,1],"metallicFactor":0,"roughnessFactor":0.5}}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"NORMAL":1},"indices":2,"material":0}]}],
        "nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}],"scene":0});
    std::fs::write(dir.join("sphere.gltf"), serde_json::to_vec(&g).unwrap()).unwrap();
    idx.len() / 3
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn cloth_shadow_uses_separate_cutoff_and_invalidates_distance_casters() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let assets = dir.join("assets");
    std::fs::create_dir(&assets).unwrap();
    image::RgbaImage::from_pixel(8, 8, image::Rgba([0u8, 0, 0, 255])).save(assets.join("ramp.png")).unwrap();
    image::RgbaImage::from_pixel(4, 4, image::Rgba([255u8, 0, 255, 255])).save(assets.join("mask.png")).unwrap();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    let mut shots = Vec::new();
    for (name, cutoff, virtual_pages) in [("clipped", 0.75, false), ("caster", 0.25, false), ("virtual", 0.25, true)] {
        let cloth = serde_json::json!({"alpha_mode":"blend","raster_queue":{"order":2470,"depth_write":true},"alpha_cutoff":cutoff,
            "double_sided":true,"toon":{"lookup_texture":"ramp.png","surface_line_texture":"mask.png",
            "shade_from_base":true,"shadow_light":[1,1,1,1],"ambient_scale":0,
            "shadow_tone_override":[1,0,0,1],"line_model":{"kind":"cloth","width":1,"edge_alpha":1,"opacity":0.5,
            "alpha_dither":0,"mip_bias":0,"clip":0.01,"clip_force":0}}});
        let rect = serde_json::json!({"kind":"triangles","vertices":[[-10,-6,-2],[10,-6,-2],[10,6,-2],[-10,6,-2]],"indices":[0,1,2,0,2,3]});
        let project = serde_json::json!({"schema":2,"name":name,"content_revision":name,"canvas":[256,192],"assets":"assets",
            "clients":[{"name":"game","adapter":"crysirror-script-v1","game":name,"systems":{"entities":[
            {"id":1,"name":"wall","geometry":rect,"material":{"base_color_factor":[0,0.6,0,1],"metallic_factor":0,"roughness_factor":1}},
            {"id":2,"name":"cloth","geometry":{"kind":"cube"},"transform":{"scale":[1.5,1.5,1.5]},"material":cloth}]}}]});
        let path = dir.join(format!("{name}.json"));
        std::fs::write(&path,serde_json::to_vec(&project).unwrap()).unwrap();
        let mut rt = Runtime::load(&path,&dir.join(name)).unwrap();
        let client = rt.client_id("game").unwrap();
        let mut env = serde_json::json!({"sun":{"direction":[0.8,0,-0.6],"intensity":3,"shadows":true},"show_sky":false,
            "intensity":0.15,"bloom":0,"ambient_occlusion":0,"temporal_aa":false,"tonemap":"none"});
        if virtual_pages {
            env["virtual_shadows"] = serde_json::json!({"texel_size":0.02,"levels":6});
        }
        rt.host.engine.submit(client,&serde_json::from_value(serde_json::json!({"world":[{"op":"set_environment","environment":env}]})).unwrap()).unwrap();
        let mut shot = |renderer: &mut Renderer, eye_z: f32, change_material: bool| {
            if change_material {
                let mut changed = cloth.clone();
                changed["alpha_cutoff"] = 0.75.into();
                let command = serde_json::from_value(serde_json::json!({"world":[{"op":"set_material","id":2,"material":changed}]})).unwrap();
                rt.host.engine.submit(client, &command).unwrap();
            }
            let commands = serde_json::from_value(serde_json::json!({"world":[{"op":"set_camera","camera":{
                "eye":[0,0,eye_z],"target":[0,0,0],"up":[0,1,0],"fov_y_degrees":50,"near":0.05,"far":100}}]})).unwrap();
            rt.host.engine.submit(client,&commands).unwrap();
            rt.tick(0,InputFrame::default()).unwrap();
            renderer.set_pbr_scene(rt.render_pbr().unwrap()).unwrap();
            renderer.capture(&rt.host.scene,&mut rt.assets,rt.project.canvas,rt.project.background).unwrap()
        };
        let image = shot(&mut renderer,6.,false);
        if virtual_pages {
            shot(&mut renderer,6.,false);
            let stable = renderer.pbr().unwrap().vsm_stats();
            assert!(stable.resident > 0 && stable.rendered == 0, "{stable:?}");
            shot(&mut renderer,6.25,false);
            let moved = renderer.pbr().unwrap().vsm_stats();
            assert!(moved.total_dirtied > stable.total_dirtied, "{stable:?} to {moved:?}");
            shot(&mut renderer,12.,false);
            let far = renderer.pbr().unwrap().vsm_stats();
            shot(&mut renderer,12.25,false);
            let further = renderer.pbr().unwrap().vsm_stats();
            assert_eq!(far.total_dirtied,further.total_dirtied);
            shot(&mut renderer,12.25,true);
            assert!(renderer.pbr().unwrap().vsm_stats().total_dirtied > further.total_dirtied);
        } else { shots.push(image); }
    }
    let [clipped, caster] = shots.as_slice() else { unreachable!() };
    // Both materials remain visible at 50% opacity. Only the independent
    // caster cutoff changes the unoccluded wall to the right of the cube.
    assert!(caster.get_pixel(128,96)[0] > 128 && clipped.get_pixel(128,96)[0] > 128);
    let mut shadow_pixels = 0;
    for y in 30..162 {
        for x in 164..248 {
            if i32::from(clipped.get_pixel(x,y)[1]) - i32::from(caster.get_pixel(x,y)[1]) > 30 {
                shadow_pixels += 1;
            }
        }
    }
    eprintln!("blended cloth shadow changed {shadow_pixels} receiver pixels");
    assert!(shadow_pixels > 100);
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn model_dither_changes_colour_depth_and_shadow_coverage() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let assets = dir.join("assets");
    std::fs::create_dir(&assets).unwrap();
    write_sphere_gltf(&assets, 12, 24);
    let project = serde_json::json!({"schema":2,"name":"dither","content_revision":"1","canvas":[256,192],"assets":"assets",
        "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"dither","systems":{"entities":[
        {"id":1,"name":"wall","geometry":{"kind":"triangles","vertices":[[-10,-6,-2],[10,-6,-2],[10,6,-2],[-10,6,-2]],"indices":[0,1,2,0,2,3]},
        "material":{"base_color_factor":[0,0.6,0,1],"metallic_factor":0,"roughness_factor":1}},
        {"id":2,"name":"actor","geometry":{"kind":"scene","asset":"sphere.gltf"},
        "material":{"unlit":true,"base_color_factor":[1,0,0,1]}}]}}]});
    let path = dir.join("project.json");
    std::fs::write(&path, serde_json::to_vec(&project).unwrap()).unwrap();
    let mut rt = Runtime::load(&path, &dir.join("state")).unwrap();
    let setup = serde_json::from_value(serde_json::json!({"world":[
        {"op":"set_camera","camera":{"eye":[0,0,6],"target":[0,0,0],"up":[0,1,0],"fov_y_degrees":50,"near":0.05,"far":40}},
        {"op":"set_environment","environment":{"sun":{"direction":[0.8,0,-0.6],"intensity":3,"shadows":true},
        "show_sky":false,"intensity":0.15,"bloom":0,"ambient_occlusion":0,"temporal_aa":false,"tonemap":"none"}}
    ]})).unwrap();
    let client = rt.client_id("game").unwrap();
    rt.host.engine.submit(client, &setup).unwrap();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    let mut shots = Vec::new();
    for (frame, dither) in [1., 0.5, 0.].into_iter().enumerate() {
        let batch = serde_json::from_value(serde_json::json!({"world":[{"op":"set_animation","id":2,"animation":{"dither":dither}}]})).unwrap();
        rt.host.engine.submit(client, &batch).unwrap();
        rt.tick(frame as u64 * 16, InputFrame::default()).unwrap();
        renderer.set_pbr_scene(rt.render_pbr().unwrap()).unwrap();
        shots.push(renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap());
    }
    let [solid, half, gone] = shots.as_slice() else { unreachable!() };
    let bayer = [1,9,3,11,13,5,15,7,4,12,2,10,16,8,14,6];
    let mut covered = 0;
    for y in 83..109 {
        for x in 115..141 {
            assert!(solid.get_pixel(x,y)[0] > 245 && gone.get_pixel(x,y)[1] > 100);
            let pixel = half.get_pixel(x,y);
            if bayer[((191-y)%4*4 + x%4) as usize] <= 8 {
                assert!(pixel[0] > 245 && pixel[1] < 10, "actor at ({x},{y}): {pixel:?}");
                covered += 1;
            } else {
                // The lit green wall includes a white dielectric specular term.
                let reference = gone.get_pixel(x,y);
                assert!(pixel[1] > 100 && pixel[0].abs_diff(reference[0]) < 3 && pixel[1].abs_diff(reference[1]) < 3,
                    "wall at ({x},{y}): {pixel:?}, uncovered {reference:?}");
            }
        }
    }
    assert_eq!(covered, 338);
    // Behind the actor, place a lit wall. Its cast shadow lies to the
    // right of the silhouette. PCF averages the half-covered shadow texels.
    let mut count = 0;
    let mut energy = [0u64; 3];
    for y in 30..162 {
        for x in 164..248 {
            let [a, b, c] = [solid, half, gone].map(|im| i32::from(im.get_pixel(x,y)[1]));
            if c - a > 30 {
                count += 1;
                for (dst, value) in energy.iter_mut().zip([a,b,c]) { *dst += value as u64; }
            }
        }
    }
    assert!(count > 100 && energy[0] < energy[1] && energy[1] < energy[2], "{count} shadow pixels, {energy:?}");
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn cluster_lod_draws_fewer_triangles_far_away_with_matching_pixels() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    let source = write_sphere_gltf(&dir.join("assets"), 96, 192);
    let shot = |distance: f32, lod: bool| {
        let p = serde_json::json!({"schema":2,"name":"lod","content_revision":"1","canvas":[320,180],"assets":"assets",
            "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"lod","systems":{"entities":[
                {"id":1,"name":"sphere","geometry":{"kind":"model","asset":"sphere.gltf","mesh":0}}]}}]});
        std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
        let mut rt = Runtime::load(&dir.join("project.json"), &dir.join(format!("s{distance}{lod}"))).unwrap();
        let mut env = serde_json::json!({"sun":{"direction":[-0.4,-1,-0.6],"intensity":3,"shadows":false},"intensity":0.3,"bloom":0,
            "ambient_occlusion":0,"temporal_aa":false,"tonemap":"none","show_sky":false});
        if lod {
            // CPU reference path (its statistics are exact per frame).
            env["geometry_lod"] = serde_json::json!({"pixel_error":1,"gpu":false});
        }
        let batch: crysirror_scene::ServiceBatch = serde_json::from_value(serde_json::json!({"world":[
            {"op":"set_camera","camera":{"eye":[0,0,distance],"target":[0,0,0],"up":[0,1,0],"fov_y_degrees":40,"near":0.05,"far":500}},
            {"op":"set_environment","environment":env}]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(), &batch).unwrap();
        rt.tick(0, InputFrame::default()).unwrap();
        let mut renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
        renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
        let img = renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap();
        (img, renderer.pbr().unwrap().lod_stats())
    };
    let (near_lod, near_stats) = shot(2.5, true);
    let (far_lod, far_stats) = shot(40., true);
    let (far_full, off_stats) = shot(40., false);
    far_lod.save(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/lod-far-test.png")).ok();
    near_lod.save(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/lod-near-test.png")).ok();
    assert_eq!(off_stats.lod_primitives, 0);
    // Zero-area pole triangles (degenerate after position welding) are dropped.
    assert!(far_stats.source_triangles <= source && far_stats.source_triangles * 100 >= source * 99, "{far_stats:?}");
    assert!(far_stats.drawn_triangles * 10 < source, "far cut {far_stats:?}");
    assert!(near_stats.drawn_triangles > far_stats.drawn_triangles * 4, "near {near_stats:?} far {far_stats:?}");
    // Within the 1 px error bound the far images agree except along the silhouette.
    let differing = far_lod.pixels().zip(far_full.pixels()).filter(|(a, b)| (0..3).any(|k| a.0[k].abs_diff(b.0[k]) > 24)).count();
    let covered = far_full.pixels().filter(|p| p.0[0] > 10).count();
    assert!(covered > 100 && differing * 10 < covered, "{differing} differing of {covered} covered pixels");
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn virtual_shadow_maps_shadow_beyond_cascade_range_and_cache_pages() {
    use glam::{Mat4, Vec3};
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    let (eye, target, size) = (Vec3::new(0., 8., 30.), Vec3::ZERO, [320u32, 180u32]);
    let shot = |vsm: bool| {
        let p = serde_json::json!({"schema":2,"name":"vsm","content_revision":"1","canvas":size,"assets":"assets",
            "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"vsm","systems":{"entities":[
                {"id":1,"name":"ground","geometry":{"kind":"cube"},"transform":{"translation":[0,-0.05,0],"scale":[200,0.1,200]},"color":[200,200,200,255]},
                {"id":2,"name":"blocker","geometry":{"kind":"cube"},"transform":{"translation":[0,1,0],"scale":[3,2,3]},"color":[200,200,200,255]}]}}]});
        std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
        let mut rt = Runtime::load(&dir.join("project.json"), &dir.join(format!("s{vsm}"))).unwrap();
        let mut env = serde_json::json!({"sun":{"direction":[0.6,-1,0],"intensity":3,"shadows":true},"intensity":0.2,"bloom":0,
            "ambient_occlusion":0,"temporal_aa":false,"tonemap":"none","shadow_distance":10,"show_sky":false});
        if vsm {
            env["virtual_shadows"] = serde_json::json!({"texel_size":0.02,"levels":10});
        }
        let batch: crysirror_scene::ServiceBatch = serde_json::from_value(serde_json::json!({"world":[
            {"op":"set_camera","camera":{"eye":eye.to_array(),"target":target.to_array(),"up":[0,1,0],"fov_y_degrees":40,"near":0.1,"far":500}},
            {"op":"set_environment","environment":env}]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(), &batch).unwrap();
        rt.tick(0, InputFrame::default()).unwrap();
        let mut renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
        renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
        let img = renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap();
    let first = renderer.pbr().unwrap().vsm_stats();
        let again = renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap();
        let cached = renderer.pbr().unwrap().vsm_stats();
        (img, again, first, cached)
    };
    let vp = Mat4::perspective_rh(40f32.to_radians(), size[0] as f32 / size[1] as f32, 0.1, 500.) * Mat4::look_at_rh(eye, target, Vec3::Y);
    let px = |img: &image::RgbaImage, w: Vec3| {
        let c = vp.project_point3(w);
        let (x, y) = (((c.x * 0.5 + 0.5) * size[0] as f32) as u32, ((0.5 - c.y * 0.5) * size[1] as f32) as u32);
        img.get_pixel(x, y).0[1] as f32
    };
    // Shadow falls toward +X (light travels +X, down): x in (1.5, 2.7) behind the box edge.
    let (shadowed, lit) = (Vec3::new(2.2, 0., 0.5), Vec3::new(-4., 0., 0.5));
    let (vsm, vsm_again, first, cached) = shot(true);
    let (csm, ..) = shot(false);
    vsm.save(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/vsm-test.png")).ok();
    csm.save(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/vsm-csm-test.png")).ok();
    assert!(px(&vsm, shadowed) < 0.5 * px(&vsm, lit), "VSM shadow {} vs lit {}", px(&vsm, shadowed), px(&vsm, lit));
    assert!(px(&csm, shadowed) > 0.8 * px(&csm, lit), "cascades end at 10 m: {} vs {}", px(&csm, shadowed), px(&csm, lit));
    assert!(first.resident > 0 && first.dropped == 0, "{first:?}");
    assert!(cached.rendered == 0 && cached.resident == first.resident, "second capture reuses pages: {cached:?}");
    assert_eq!(vsm.as_raw(), vsm_again.as_raw(), "cached pages give the same image");
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn moving_casters_rerender_only_their_virtual_shadow_pages() {
    use glam::{Mat4, Vec3};
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    let (eye, target, size) = (Vec3::new(0., 25., 25.), Vec3::ZERO, [320u32, 180u32]);
    let p = serde_json::json!({"schema":2,"name":"vsm-move","content_revision":"1","canvas":size,"assets":"assets",
        "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"vsm","systems":{"entities":[
            {"id":1,"name":"ground","geometry":{"kind":"cube"},"transform":{"translation":[0,-0.05,0],"scale":[200,0.1,200]},"color":[200,200,200,255]},
            {"id":2,"name":"mover","geometry":{"kind":"cube"},"transform":{"translation":[-8,1,0],"scale":[2,2,2]},"color":[200,200,200,255]},
            {"id":3,"name":"pillar","geometry":{"kind":"cube"},"transform":{"translation":[8,2,0],"scale":[1,4,1]},"color":[200,200,200,255]}]}}]});
    std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
    let mut rt = Runtime::load(&dir.join("project.json"), &dir.join("s")).unwrap();
    let client = rt.client_id("game").unwrap();
    let batch: crysirror_scene::ServiceBatch = serde_json::from_value(serde_json::json!({"world":[
        {"op":"set_camera","camera":{"eye":eye.to_array(),"target":target.to_array(),"up":[0,1,0],"fov_y_degrees":50,"near":0.1,"far":500}},
        {"op":"set_environment","environment":{"sun":{"direction":[0,-1,0.5],"intensity":3,"shadows":true},"intensity":0.2,"bloom":0,
            "ambient_occlusion":0,"temporal_aa":false,"tonemap":"none","show_sky":false,"virtual_shadows":{}}}]})).unwrap();
    rt.host.engine.submit(client, &batch).unwrap();
    rt.tick(0, InputFrame::default()).unwrap();
    let mut renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
    renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
    let before = renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap();
    before.save(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/vsm-move-before-test.png")).ok();
    let first = renderer.pbr().unwrap().vsm_stats();
    let resident = first.resident;
    // Move the box 6 m along +Z; the pillar stays.
    let mv: crysirror_scene::ServiceBatch = serde_json::from_value(serde_json::json!({"world":[
        {"op":"set_transform","id":2,"transform":{"translation":[-8,1,6],"scale":[2,2,2]}}]})).unwrap();
    rt.host.engine.submit(client, &mv).unwrap();
    rt.tick(16, InputFrame::default()).unwrap();
    renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
    let after = renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap();
    let stats = renderer.pbr().unwrap().vsm_stats();
    after.save(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/vsm-move-test.png")).ok();
    let vp = Mat4::perspective_rh(50f32.to_radians(), size[0] as f32 / size[1] as f32, 0.1, 500.) * Mat4::look_at_rh(eye, target, Vec3::Y);
    let px = |img: &image::RgbaImage, w: Vec3| {
        let c = vp.project_point3(w);
        img.get_pixel(((c.x * 0.5 + 0.5) * size[0] as f32) as u32, ((0.5 - c.y * 0.5) * size[1] as f32) as u32).0[1] as f32
    };
    // Light travels toward +Z: each shadow extends 0.5 × height beyond the
    // caster's +Z face (box: z 1..2, pillar: z 0.5..2.5).
    let lit = px(&before, Vec3::new(0., 0., 3.));
    let pillar_shadow = |img| px(img, Vec3::new(8., 0., 1.5));
    assert!(stats.invalidations == 0, "no full invalidation: {stats:?}");
    let rerendered = stats.total_rendered - first.total_rendered;
    eprintln!("VSM move: re-rendered {rerendered} of {resident} resident pages, dirtied {}", stats.total_dirtied - first.total_dirtied);
    assert!(stats.total_dirtied > first.total_dirtied && rerendered > 0 && (rerendered as usize) < resident,
        "only pages near the box re-render: {rerendered} of {resident} ({stats:?})");
    assert!(pillar_shadow(&before) < 0.6 * lit, "pillar casts a shadow");
    assert_eq!(pillar_shadow(&before), pillar_shadow(&after), "unmoved pillar shadow is identical");
    // Inside the new shadow (its far edge is softened by the level-4 texels
    // this 180-px-high view selects).
    assert!(px(&after, Vec3::new(-8., 0., 7.2)) < 0.6 * lit, "shadow follows the box");
    // The box's old ground footprint edge (still on screen) is lit again.
    let old_edge = Vec3::new(-8., 0., 1.5);
    assert!(px(&before, old_edge) < 0.6 * lit && px(&after, old_edge) > 0.9 * lit, "old shadow cleared: {} -> {} (lit {lit})", px(&before, old_edge), px(&after, old_edge));
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn gpu_cluster_selection_matches_the_cpu_cut_and_frustum_culls_the_main_view() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    write_sphere_gltf(&dir.join("assets"), 96, 192);
    let shot = |eye: [f32; 3], target: [f32; 3], gpu_mode: bool| {
        let p = serde_json::json!({"schema":2,"name":"lod-gpu","content_revision":"1","canvas":[320,180],"assets":"assets",
            "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"lod","systems":{"entities":[
                {"id":1,"name":"sphere","geometry":{"kind":"model","asset":"sphere.gltf","mesh":0}}]}}]});
        std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
        let mut rt = Runtime::load(&dir.join("project.json"), &dir.join(format!("s{eye:?}{gpu_mode}"))).unwrap();
        let env = serde_json::json!({"sun":{"direction":[-0.4,-1,-0.6],"intensity":3,"shadows":false},"intensity":0.3,"bloom":0,
            "ambient_occlusion":0,"temporal_aa":false,"tonemap":"none","show_sky":false,"geometry_lod":{"pixel_error":1,"gpu":gpu_mode}});
        let batch: crysirror_scene::ServiceBatch = serde_json::from_value(serde_json::json!({"world":[
            {"op":"set_camera","camera":{"eye":eye,"target":target,"up":[0,1,0],"fov_y_degrees":40,"near":0.01,"far":500}},
            {"op":"set_environment","environment":env}]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(), &batch).unwrap();
        rt.tick(0, InputFrame::default()).unwrap();
        let mut renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
        renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
        let img = renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap();
        let pbr = renderer.pbr().unwrap();
        let counts = if gpu_mode { pbr.debug_gpu_lod_counts(1).unwrap() } else { vec![] };
        (img, pbr.lod_stats(), counts)
    };
    for eye in [[0., 0., 2.5], [0., 0., 12.], [0., 0., 40.]] {
        let (cpu_img, cpu, _) = shot(eye, [0., 0., 0.], false);
        let (gpu_img, _, counts) = shot(eye, [0., 0., 0.], true);
        let (main, shadow) = counts[0];
        assert_eq!(shadow as usize, cpu.drawn_triangles * 3, "unculled GPU cut = CPU cut at {eye:?}");
        // At 2.5 m the sphere (angular radius 23.6°) exceeds the 40° view, so
        // the main view may cull; from 12 m on it is fully inside.
        if eye[2] > 10. {
            assert_eq!(main, shadow, "whole sphere visible at {eye:?}");
        } else {
            assert!(main <= shadow);
        }
        let differing = cpu_img.pixels().zip(gpu_img.pixels()).filter(|(a, b)| (0..3).any(|k| a.0[k].abs_diff(b.0[k]) > 2)).count();
        assert!(differing <= 4, "{differing} pixels differ at {eye:?}");
    }
    // Close-up of one side: the main view culls clusters outside the frustum,
    // the shadow cut keeps them.
    let (_, _, counts) = shot([0., 0., 1.3], [0.6, 0., 0.], true);
    let (main, shadow) = counts[0];
    assert!(main * 2 < shadow, "frustum culling main {main} vs shadow {shadow}");
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn irradiance_volume_bounces_emissive_light_onto_the_room() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    let shot = |gi: bool| {
        let white = serde_json::json!({"base_color_factor":[0.8,0.8,0.8,1],"roughness_factor":0.9});
        let slab = |id: u32, t: [f32; 3], s: [f32; 3], m: &serde_json::Value| serde_json::json!({"id":id,"name":format!("slab{id}"),
            "geometry":{"kind":"cube"},"transform":{"translation":t,"scale":s},"material":m});
        let mut entities = vec![
            slab(1, [0., -0.1, 0.], [10., 0.2, 10.], &white),
            slab(2, [0., 4.1, 0.], [10., 0.2, 10.], &white),
            slab(3, [5.1, 2., 0.], [0.2, 4., 10.], &white),
            slab(4, [0., 2., 5.1], [10., 4., 0.2], &white),
            slab(5, [0., 2., -5.1], [10., 4., 0.2], &white),
            slab(6, [-5.1, 2., 0.], [0.2, 4., 10.], &serde_json::json!({"base_color_factor":[0,0,0,1],"emissive_factor":[1,0.05,0.05],"emissive_strength":4})),
        ];
        if gi {
            entities.push(serde_json::json!({"id":7,"name":"gi","transform":{"translation":[0,2,0]},
                "irradiance_volume":{"extent":[4.9,1.95,4.9],"counts":[6,3,6],"probes_per_frame":108}}));
        }
        let p = serde_json::json!({"schema":2,"name":"gi","content_revision":"1","canvas":[160,90],"assets":"assets",
            "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"gi","systems":{"entities":entities}}]});
        std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
        let mut rt = Runtime::load(&dir.join("project.json"), &dir.join(format!("s{gi}"))).unwrap();
        let batch: crysirror_scene::ServiceBatch = serde_json::from_value(serde_json::json!({"world":[
            {"op":"set_camera","camera":{"eye":[3,3,3],"target":[-2,0,0],"up":[0,1,0],"fov_y_degrees":60,"near":0.05,"far":100}},
            {"op":"set_environment","environment":{"sun":{"direction":[0,-1,0],"intensity":0,"shadows":false},"intensity":0,"bloom":0,
                "ambient_occlusion":0,"temporal_aa":false,"tonemap":"none","show_sky":false}}]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(), &batch).unwrap();
        rt.tick(0, InputFrame::default()).unwrap();
        let mut renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
        renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
        renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap()
    };
    let off = shot(false);
    let on = shot(true);
    on.save(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/gi-test.png")).ok();
    off.save(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/gi-off-test.png")).ok();
    // Floor centre of the image (in front of the red wall).
    let (a, b) = (off.get_pixel(80, 70).0, on.get_pixel(80, 70).0);
    assert!(a[0] < 5 && a[1] < 5, "no GI: emissive light does not reach the floor {a:?}");
    assert!(b[0] > 40 && b[0] as i32 > b[1] as i32 + 25, "GI: floor lit red by the emissive wall {b:?}");
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn irradiance_visibility_stops_light_leaking_through_a_wall_and_disables_buried_probes() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    // Two closed rooms split by a 0.2 m wall at x = 0. The left room has a red
    // emissive wall; the right room has no light at all. Probes at x = ±0.98
    // straddle the wall, and a pillar in the right room buries three probes.
    let shot = |gi: Option<bool>, eye: [f32; 3], target: [f32; 3]| {
        let white = serde_json::json!({"base_color_factor":[0.8,0.8,0.8,1],"roughness_factor":0.9});
        let slab = |id: u32, t: [f32; 3], s: [f32; 3], m: &serde_json::Value| serde_json::json!({"id":id,"name":format!("slab{id}"),
            "geometry":{"kind":"cube"},"transform":{"translation":t,"scale":s},"material":m});
        let mut entities = vec![
            slab(1, [0., -0.1, 0.], [10.4, 0.2, 10.4], &white),
            slab(2, [0., 4.1, 0.], [10.4, 0.2, 10.4], &white),
            slab(3, [5.1, 2., 0.], [0.2, 4., 10.], &white),
            slab(4, [0., 2., 5.1], [10., 4., 0.2], &white),
            slab(5, [0., 2., -5.1], [10., 4., 0.2], &white),
            slab(6, [-5.1, 2., 0.], [0.2, 4., 10.], &serde_json::json!({"base_color_factor":[0,0,0,1],"emissive_factor":[1,0.05,0.05],"emissive_strength":4})),
            slab(8, [0., 2., 0.], [0.2, 4., 10.], &white),
            slab(9, [2.94, 2., 2.94], [1.2, 4., 1.2], &white),
        ];
        if let Some(visibility) = gi {
            entities.push(serde_json::json!({"id":7,"name":"gi","transform":{"translation":[0,2,0]},
                "irradiance_volume":{"extent":[4.9,1.95,4.9],"counts":[6,3,6],"probes_per_frame":108,"visibility":visibility}}));
        }
        let p = serde_json::json!({"schema":2,"name":"gi","content_revision":"1","canvas":[160,90],"assets":"assets",
            "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"gi","systems":{"entities":entities}}]});
        std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
        let mut rt = Runtime::load(&dir.join("project.json"), &dir.join(format!("s{gi:?}{eye:?}"))).unwrap();
        let batch: crysirror_scene::ServiceBatch = serde_json::from_value(serde_json::json!({"world":[
            {"op":"set_camera","camera":{"eye":eye,"target":target,"up":[0,1,0],"fov_y_degrees":60,"near":0.05,"far":100}},
            {"op":"set_environment","environment":{"sun":{"direction":[0,-1,0],"intensity":0,"shadows":false},"intensity":0,"bloom":0,
                "ambient_occlusion":0,"temporal_aa":false,"tonemap":"none","show_sky":false}}]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(), &batch).unwrap();
        rt.tick(0, InputFrame::default()).unwrap();
        let mut renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
        renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
        let image = renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap();
        let pbr = renderer.pbr().unwrap();
        let states = if gi.is_some() { pbr.debug_gi_probe_states().unwrap() } else { Vec::new() };
        (image, states, pbr.gi_stats())
    };
    let red = |img: &image::RgbaImage| img.pixels().map(|p| p.0[0] as f64).sum::<f64>() / img.pixels().len() as f64;
    // The dark room, looking at the floor along the dividing wall.
    let (dark_eye, dark_target) = ([4.5, 3.5, -4.], [0.3, 0., 0.]);
    let (none, ..) = shot(None, dark_eye, dark_target);
    let (leaky, ..) = shot(Some(false), dark_eye, dark_target);
    let (tight, states, stats) = shot(Some(true), dark_eye, dark_target);
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist");
    leaky.save(out.join("gi-leak-off-test.png")).ok();
    tight.save(out.join("gi-leak-on-test.png")).ok();
    let (r0, r1, r2) = (red(&none), red(&leaky), red(&tight));
    println!("dark room mean red: no GI {r0:.2}, no visibility {r1:.2}, visibility {r2:.2}");
    assert!(r0 < 1.0, "no light source in the dark room: {r0}");
    assert!(r1 > 8.0, "without visibility the red light leaks through the wall: {r1}");
    assert!(r2 < r1 * 0.25, "visibility removes most of the leak: {r2} vs {r1}");
    // The lit room keeps its bounce light.
    let (lit, ..) = shot(Some(true), [-1., 3., 3.], [-4., 0., 0.]);
    lit.save(out.join("gi-leak-lit-test.png")).ok();
    assert!(red(&lit) > 30.0, "the lit room is still lit by GI: {}", red(&lit));
    // Probe classification: exactly the three probes inside the pillar
    // (x = 2.94, z = 2.94 at every height) are disabled.
    assert_eq!(states.len(), 108);
    assert!(states.iter().all(|s| s[2] == 1.0), "every probe was refreshed");
    let disabled: Vec<usize> = (0..108).filter(|&i| states[i][0] < 0.5).collect();
    let expected: Vec<usize> = (0..3).map(|y| 4 + 6 * (y + 3 * 4)).collect();
    println!("disabled probes {disabled:?}, back-face fractions {:?}", disabled.iter().map(|&i| states[i][1]).collect::<Vec<_>>());
    assert_eq!(disabled, expected, "buried probes are disabled");
    assert!(stats.converged && stats.sweeps >= 3, "{stats:?}");
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn irradiance_volume_idles_when_converged_and_restarts_after_a_change() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    let white = serde_json::json!({"base_color_factor":[0.8,0.8,0.8,1],"roughness_factor":0.9});
    let slab = |id: u32, t: [f32; 3], s: [f32; 3], m: &serde_json::Value| serde_json::json!({"id":id,"name":format!("slab{id}"),
        "geometry":{"kind":"cube"},"transform":{"translation":t,"scale":s},"material":m});
    let entities = vec![
        slab(1, [0., -0.1, 0.], [10., 0.2, 10.], &white),
        slab(2, [0., 4.1, 0.], [10., 0.2, 10.], &white),
        slab(3, [-5.1, 2., 0.], [0.2, 4., 10.], &serde_json::json!({"base_color_factor":[0,0,0,1],"emissive_factor":[1,0.05,0.05],"emissive_strength":4})),
        serde_json::json!({"id":7,"name":"gi","transform":{"translation":[0,2,0]},
            "irradiance_volume":{"extent":[4.9,1.95,4.9],"counts":[4,2,4],"probes_per_frame":32}}),
    ];
    let p = serde_json::json!({"schema":2,"name":"gi","content_revision":"1","canvas":[96,54],"assets":"assets",
        "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"gi","systems":{"entities":entities}}]});
    std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
    let mut rt = Runtime::load(&dir.join("project.json"), &dir.join("s")).unwrap();
    let client = rt.client_id("game").unwrap();
    let batch: crysirror_scene::ServiceBatch = serde_json::from_value(serde_json::json!({"world":[
        {"op":"set_camera","camera":{"eye":[3,3,3],"target":[-2,0,0],"up":[0,1,0],"fov_y_degrees":60,"near":0.05,"far":100}},
        {"op":"set_environment","environment":{"sun":{"direction":[0,-1,0],"intensity":0,"shadows":false},"intensity":0,"bloom":0,
            "ambient_occlusion":0,"temporal_aa":false,"tonemap":"none","show_sky":false}}]})).unwrap();
    rt.host.engine.submit(client, &batch).unwrap();
    rt.tick(0, InputFrame::default()).unwrap();
    let mut renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
    renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
    let first = renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap();
    let s1 = renderer.pbr().unwrap().gi_stats();
    assert!(s1.converged && s1.total_refreshed >= 3 * 32, "{s1:?}");
    // Nothing changed: no refreshes at all (idle_probes_per_frame = 0).
    let again = renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap();
    let s2 = renderer.pbr().unwrap().gi_stats();
    assert_eq!(s2.total_refreshed, s1.total_refreshed, "converged volume idles");
    assert!(first == again, "idle frames reproduce the image");
    // Moving the emissive wall restarts the refresh sweeps.
    let mv: crysirror_scene::ServiceBatch = serde_json::from_value(serde_json::json!({"world":[
        {"op":"set_transform","id":3,"transform":{"translation":[-3.,2.,0.],"scale":[0.2,4.,10.]}}]})).unwrap();
    rt.host.engine.submit(client, &mv).unwrap();
    rt.tick(0, InputFrame::default()).unwrap();
    renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
    let moved = renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap();
    let s3 = renderer.pbr().unwrap().gi_stats();
    assert!(s3.total_refreshed >= s2.total_refreshed + 3 * 32, "change restarts refreshes: {s3:?}");
    assert!(first != moved, "the moved light source changes the lighting");
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn puppet_layers_render_meshes_with_masks_blends_and_deformation() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("assets/p")).unwrap();
    image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 255, 255, 255])).save(dir.join("assets/p/white.png")).unwrap();
    // 100×100 rig: a red face, an invisible mask window (40..60), a blue
    // dot (30..70) clipped to the window, a green ring (30..70) drawn
    // outside the window only, and a red arm rotated by `angle`.
    let quad = |id: &str, x: f32, y: f32, w: f32, h: f32, rgba: [f32; 4], order: i32| {
        serde_json::json!({"id":id,"texture":0,"positions":[[x,y],[x+w,y],[x,y+h],[x+w,y+h]],
            "uvs":[[0,0],[1,0],[0,1],[1,1]],"indices":[0,1,2,2,1,3],"colors":[rgba,rgba,rgba,rgba],"order":order})
    };
    let mut window = quad("window", 40., 40., 20., 20., [1.; 4], 1);
    window["visible"] = false.into();
    let mut dot = quad("dot", 30., 30., 40., 40., [0., 0., 1., 1.], 3);
    dot["masks"] = serde_json::json!(["window"]);
    let mut ring = quad("ring", 30., 30., 40., 40., [0., 1., 0., 1.], 2);
    ring["masks"] = serde_json::json!(["window"]);
    ring["invert_mask"] = true.into();
    let mut arm = quad("arm", 50., 0., 4., 20., [1., 1., 0., 1.], 4);
    arm["deformer"] = "shoulder".into();
    let rig = serde_json::json!({"format":"crysirror-puppet","version":1,"size":[100,100],"textures":["white.png"],
        "parameters":[{"id":"angle","min":-90,"max":90,"default":0}],
        "deformers":[{"id":"shoulder","pivot":[52,20],"keyforms":[{"parameter":"angle","keys":[{"value":-90,"rotation":-90},{"value":90,"rotation":90}]}]}],
        "parts":[quad("face", 10., 10., 80., 80., [1., 0., 0., 1.], 0), window, ring, dot, arm]});
    std::fs::write(dir.join("assets/p/rig.json"), serde_json::to_vec(&rig).unwrap()).unwrap();
    let p = serde_json::json!({"schema":2,"name":"puppet","content_revision":"1","canvas":[100,100],"assets":"assets",
        "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"puppet",
            "systems":{"layers":[{"id":1,"rect":[0,0,100,100],"paint":{"kind":"puppet","asset":"p/rig.json"}}]}}]});
    std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
    let mut rt = Runtime::load(&dir.join("project.json"), &dir.join("s")).unwrap();
    rt.tick(16, InputFrame::default()).unwrap();
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    let mut shot = |rt: &mut Runtime| {
        renderer.set_engine_frame(rt.host.engine.frame(rt.project.canvas).unwrap()).unwrap();
        renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, [0, 0, 0, 255]).unwrap()
    };
    let rest = shot(&mut rt);
    rest.save(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/puppet-test.png")).ok();
    let px = |img: &image::RgbaImage, x, y| img.get_pixel(x, y).0;
    assert_eq!(px(&rest, 50, 50)[..3], [0, 0, 255], "dot inside the mask window");
    assert_eq!(px(&rest, 35, 50)[..3], [0, 255, 0], "inverted ring outside the window, dot clipped");
    assert_eq!(px(&rest, 20, 80)[..3], [255, 0, 0], "face");
    assert_eq!(px(&rest, 3, 3)[..3], [0, 0, 0], "transparent outside the puppet");
    assert_eq!(px(&rest, 52, 10)[..3], [255, 255, 0], "arm hangs up at rest");
    // Rotate the arm 90°: it now points left of the shoulder.
    let batch: crysirror_scene::ServiceBatch = serde_json::from_value(serde_json::json!({"layers":[
        {"op":"puppet","id":1,"command":{"kind":"set_parameter","parameter":"angle","value":90}}]})).unwrap();
    rt.host.engine.submit(rt.client_id("game").unwrap(), &batch).unwrap();
    rt.tick(16, InputFrame::default()).unwrap();
    let turned = shot(&mut rt);
    turned.save(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/puppet-turned-test.png")).ok();
    assert_eq!(px(&turned, 52, 10)[..3], [255, 0, 0], "arm left its rest position");
    let yellow = |img: &image::RgbaImage, x0: u32, x1: u32, y0: u32, y1: u32| {
        (x0..x1).flat_map(|x| (y0..y1).map(move |y| (x, y))).filter(|(x, y)| px(img, *x, *y)[..3] == [255, 255, 0]).count()
    };
    assert!(yellow(&turned, 53, 75, 17, 24) > 30, "rotated arm extends sideways from the shoulder");
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn raster_quality_switch_and_scaled_capture_render_pixels() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let tmp = tempfile::tempdir().unwrap();
    let mut rt = pbr_runtime(tmp.path(), true);
    let mut scene = rt.render_pbr().unwrap().unwrap();
    scene.environment.temporal_aa = false;
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    let mut images = Vec::new();
    for samples in [1, 2, 4, 8] {
        scene.environment.raster_quality = Some(crysirror_scene::view::RasterQuality {
            samples, shadow_map_size: 1024, anisotropy: if samples == 1 { 1 } else { 16 },
        });
        renderer.set_pbr_scene(Some(scene.clone())).unwrap();
        let pixels = renderer.capture_scaled(
            &rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background, 2,
        ).unwrap();
        assert_eq!(pixels.dimensions(), (640, 360));
        let center = pixels.get_pixel(320, 190).0;
        assert!(center[0] > center[1] && center[0] > center[2], "{samples}: {center:?}");
        images.push(pixels);
    }
    assert_ne!(images[0], images[2], "changing MSAA must affect rendered pixels");
}

#[test]
#[ignore = "requires a real GPU"]
fn projected_ground_normal_changes_lit_receiver_not_clear_background() {
    use crysirror_scene::surface_print::{NormalKernel, ProjectedNormals, Stamp};
    let tmp=tempfile::tempdir().unwrap();
    let mut rt=pbr_runtime(tmp.path(),false);
    let mut scene=rt.render_pbr().unwrap().unwrap();
    scene.environment.bloom=0.; scene.environment.temporal_aa=false; scene.environment.auto_exposure=None;
    let instance=wgpu::Instance::default();
    let gpu=Arc::new(pollster::block_on(Gpu::request(&instance,None)).unwrap());
    let kernel=Arc::new(NormalKernel{size:[2,2],texels:vec![u32::from_le_bytes([128,225,120,0]);4],
        uv_scale:0.,uv_bias:0.,normal_strength:1.,opacity:1.});
    let mut captures=Vec::new();
    for on in [false,true,false] {
        let mut renderer=Renderer::new(gpu.clone(),wgpu::TextureFormat::Rgba8UnormSrgb);
        scene.environment.projected_normals=on.then(||Arc::new(ProjectedNormals{kernel:kernel.clone(),
            stamps:vec![Stamp{center:[1.,0.1,1.],forward:[0.,1.],half_extents:[0.85,0.25,0.85]}]}));
        renderer.set_pbr_scene(Some(scene.clone())).unwrap();
        captures.push(renderer.capture(&rt.host.scene,&mut rt.assets,rt.project.canvas,rt.project.background).unwrap());
    }
    assert!(captures[0]==captures[2],"empty ground normal field must reproduce the same reference render");
    let diff=captures[0].as_raw().chunks_exact(4).zip(captures[1].as_raw().chunks_exact(4)).filter(|(a,b)|a!=b).count();
    assert!(diff>10 && diff<captures[0].as_raw().len()/16,"affected receiver pixels {diff}");
    let mut bbox=[320u32,180u32,0u32,0u32];
    for y in 0..180 {for x in 0..320 {if captures[0].get_pixel(x,y)!=captures[1].get_pixel(x,y) {
        bbox[0]=bbox[0].min(x);bbox[1]=bbox[1].min(y);bbox[2]=bbox[2].max(x);bbox[3]=bbox[3].max(y);
    }}}
    eprintln!("changed {diff} receiver samples; bounds {bbox:?}");
    assert!(captures[0].get_pixel(0,0)==captures[1].get_pixel(0,0) &&
            captures[0].get_pixel(319,0)==captures[1].get_pixel(319,0),"sky endpoints changed");
    if let Some(path)=std::env::var_os("CRYSIRROR_PROJECTED_NORMAL_TEST_DIR"){
        let path=Path::new(&path);
        captures[0].save(path.join("receiver-reference.png")).unwrap();
        captures[1].save(path.join("receiver-projection.png")).unwrap();
    }
}

#[test]
#[ignore="requires a real wgpu adapter; execute explicitly"]
fn planar_reflection_captures_opaque_actor_over_a_receiver() {
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let shot = |env: serde_json::Value| {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        let p = serde_json::json!({"schema":2,"name":"ssr","content_revision":"1","canvas":[160,90],"assets":"assets",
            "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"ssr","systems":{"entities":[
                {"id":1,"name":"mirror","geometry":{"kind":"cube"},"transform":{"translation":[0,-0.05,-10],"scale":[40,0.1,40]},
                 "material":{"base_color_factor":[1,1,1,1],"alpha_mode":"blend","double_sided":true,"effect":{"kind":"planar_water","brightness":1.0,"exponent":1.0,"clamp":[0.0,1.0],"incidence":[0.98,0.98]}}},
                {"id":2,"name":"red","geometry":{"kind":"cube"},"transform":{"translation":[0,1,-6],"scale":[2,2,0.5]},
                 "material":{"base_color_factor":[1,0,0,1],"unlit":true}}]}}]});
        std::fs::write(dir.join("project.json"), serde_json::to_vec(&p).unwrap()).unwrap();
        let mut rt = Runtime::load(&dir.join("project.json"), &dir.join("state")).unwrap();
        let batch: crysirror_scene::ServiceBatch = serde_json::from_value(serde_json::json!({"world":[
            {"op":"set_camera","camera":{"eye":[0,1,0],"target":[0,0.6,-10],"up":[0,1,0],"fov_y_degrees":60,"near":0.05,"far":200}},
            {"op":"set_environment","environment":env}]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(), &batch).unwrap();
        rt.tick(0, InputFrame::default()).unwrap();
        let mut renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
        renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
        renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap()
    };
    let base = serde_json::json!({"sun":{"direction":[0.2,-1,0.3],"intensity":0,"shadows":false},"intensity":1,"bloom":0,
        "ambient_occlusion":0,"temporal_aa":false,"tonemap":"none"});
    let mut with = base.clone();
    with["planar_reflection"] = serde_json::json!([0,1,0,0]);
    let off = shot(base);
    let on = shot(with);
    let red=|p:[u8;4]|p[0]>128 && i32::from(p[0])>i32::from(p[1])+75 && i32::from(p[0])>i32::from(p[2])+75;
    let n=(51..85).flat_map(|y|(25..135).map(move|x|(x,y))).filter(|(x,y)|red(on.get_pixel(*x,*y).0)&&!red(off.get_pixel(*x,*y).0)).count();
    assert!(n>15,"planar receiver has only {n} newly reflected red pixels");
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn camera_volume_glow_vignette_and_fog_reach_pixels() {
    use serde_json::json;
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    let project = json!({"schema":2,"name":"camera","content_revision":"1","canvas":[160,90],"assets":"assets",
        "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"camera","systems":{"entities":[
            {"id":1,"name":"wall","geometry":{"kind":"cube"},"transform":{"translation":[0,0,-10],"scale":[60,35,0.05]},"color":[0,0,0,255]}]}}]});
    std::fs::write(dir.join("project.json"), serde_json::to_vec(&project).unwrap()).unwrap();
    let mut rt = Runtime::load(&dir.join("project.json"), &dir.join("state")).unwrap();
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    // 2^3 cube: red gets blue, green is inverted, blue is fixed black.
    let lut = image::RgbaImage::from_fn(4,2,|x,y| image::Rgba([((x/2)*255) as u8,(y*255) as u8,0,255]));
    lut.save(dir.join("assets/table.png")).unwrap();
    let mut shot = |model: &str, glow: serde_json::Value, vignette: serde_json::Value, mix:f32| {
        let table=if mix>0. {json!({"texture":"table.png","contribution":mix})} else {json!(null)};
        let batch: crysirror_scene::ServiceBatch = serde_json::from_value(json!({"world":[
            {"op":"set_camera","camera":{"eye":[0,0,0],"target":[0,0,-1],"up":[0,1,0],"fov_y_degrees":70,"near":0.1,"far":100}},
            {"op":"set_environment","environment":{"sun":null,"ambient":[0,0,0],"intensity":0,"bloom":0,"ambient_occlusion":0,"temporal_aa":false,"tonemap":"none",
             "glow":glow,"vignette":vignette,"color_lut":table,"fog":{"color":[1,1,1],"density":0.12,"height_falloff":0,
             "start_distance":0,"end_distance":20,"max_opacity":1,"model":model}}}]})).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(), &batch).unwrap();
        rt.tick(0, InputFrame::default()).unwrap();
        renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
        let img = renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).unwrap();
        [img.get_pixel(80,45).0, img.get_pixel(8,45).0]
    };
    let linear = "linear_view_depth";
    let base = shot(linear, json!(null), json!(null),0.);
    let exp = shot("exponential_view_depth", json!(null), json!(null),0.);
    let edge = shot(linear, json!(null), json!({"center":[0.5,0.5],"scale":2,"color":[0,0,0],"exponent":1,"power":1,"circular":false}),0.);
    let glow = |t:f32| json!({"threshold":t,"knee":0.05,"clamp":4.,"gain":[1,0,0]});
    let dark = shot(linear, glow(0.8), json!(null),0.);
    let lit = shot(linear, glow(0.1), json!(null),0.);
    // Mixed levels of an even picture keep its brightness at any scatter;
    // added levels pile up.
    let spread = |g:f32,s:Option<f32>| json!({"threshold":0.,"knee":0.,"clamp":4.,"gain":[0,g,0],"scatter":s});
    let [near, far, sum] = [Some(0.2), Some(0.8), None].map(|s| shot(linear, spread(0.2, s), json!(null),0.)[0]);
    eprintln!("near={near:?} far={far:?} sum={sum:?}");
    assert!(near[1] > base[0][1] + 5 && near[1].abs_diff(far[1]) <= 3 && sum[1] > near[1] + 10);
    let graded = shot(linear, json!(null), json!(null),1.);
    let half = shot(linear, json!(null), json!(null),0.5);
    let off = shot(linear, json!(null), json!(null),0.);
    eprintln!("graded={graded:?} half={half:?}");
    assert!(graded[0][0].abs_diff(187)<3 && graded[0][1].abs_diff(68)<3 && graded[0][2]<2);
    assert!(half[0][1].abs_diff(128)<3 && half[0][2].abs_diff(94)<3);
    eprintln!("linear={base:?} exp={exp:?} vignette={edge:?} high={dark:?} low={lit:?} reset={off:?}");
    assert!(base[0][0].abs_diff(187) <= 3 && exp[0][0].abs_diff(218) <= 3);
    assert!(base[0][0].abs_diff(base[1][0]) <= 1 && exp[0][0].abs_diff(exp[1][0]) <= 1);
    assert!(edge[0][0].abs_diff(base[0][0]) <= 1 && edge[1][0] < 100);
    assert_eq!(dark,base);
    assert!(lit[0][0] > base[0][0]+10 && lit[0][1] == base[0][1]);
    assert_eq!(off,base);
}

#[test]
#[ignore = "requires a GPU; SMAA coverage and depth discontinuities"]
fn smaa_preserves_interiors_and_focus_occlusion() {
    use serde_json::json;
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    std::fs::create_dir(path.join("assets")).unwrap();
    let input = path.join("project.json");
    let project = json!({"schema":2,"name":"diagonal","content_revision":"1","canvas":[96,96],"assets":"assets",
        "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"edge","systems":{"entities":[
            {"id":1,"name":"far background","geometry":{"kind":"cube"},"transform":{"translation":[0,0,-30],"scale":[140,140,0.01]},
             "material":{"unlit":true,"base_color_factor":[0,0,0,1]}},
            {"id":2,"name":"focused diagonal","geometry":{"kind":"cube"},"transform":{"translation":[0,0,-7],"rotation_degrees":[0,0,23],"scale":[140,28,0.01]},
             "material":{"unlit":true,"base_color_factor":[1,1,1,1]}}
        ]}}]});
    std::fs::write(&input,serde_json::to_vec(&project).unwrap()).unwrap();
    let mut rt = Runtime::load(&input,&path.join("state")).unwrap();
    let mut renderer = Renderer::new(gpu,wgpu::TextureFormat::Rgba8UnormSrgb);
    let mut capture = |quality:Option<u8>,lens:bool| {
        let batch = json!({"world":[
            {"op":"set_camera","camera":{"eye":[0,0,0],"target":[0,0,-1],"up":[0,1,0],"near":0.1,"far":100,"fov_y_degrees":60,"orthographic":[-48,48,48,-48]}},
            {"op":"set_environment","environment":{"sun":null,"ambient":[0,0,0],"intensity":0,"show_sky":false,"bloom":0,
                "ambient_occlusion":0,"raster_quality":{"samples":1},"temporal_aa":false,"tonemap":"none",
                "smaa":quality,"thin_lens":lens.then_some([7.,4.,10.])
            }}
        ]});
        let b:crysirror_scene::ServiceBatch=serde_json::from_value(batch).unwrap();
        rt.host.engine.submit(rt.client_id("game").unwrap(),&b).unwrap();
        rt.tick(0,InputFrame::default()).unwrap();
        renderer.set_pbr_scene(Some(rt.render_pbr().unwrap().unwrap())).unwrap();
        renderer.capture(&rt.host.scene,&mut rt.assets,rt.project.canvas,rt.project.background).unwrap()
    };
    let raw = capture(None,false);
    assert!(raw.get_pixel(48,48)[0]>250 && raw.get_pixel(48,2)[0]<3);
    for q in 0..=2 {
        let aa = capture(Some(q), false);
        let altered=aa.enumerate_pixels().filter(|(x,y,p)| {
            let value=p[0];
            if (4..92).contains(x) && (4..92).contains(y) && value.abs_diff(raw.get_pixel(*x,*y)[0])>3 {
                assert!((1..255).contains(&value));
                let adjacent=[(*x-1,*y),(*x+1,*y),(*x,*y-1),(*x,*y+1)];
                assert!(adjacent.iter().any(|&(u,v)|raw.get_pixel(u,v)[0].abs_diff(raw.get_pixel(*x,*y)[0])>200));
                true
            } else {false}
        }).count();
        eprintln!("SMAA quality={q} changed boundary pixels={altered}");
        assert!(altered>60);
    }
    let focused = capture(None,true);
    assert_eq!(raw,focused,"blur leaked across a focused foreground silhouette");
    assert_eq!(raw,capture(None,false));
}
