//! Real sampler aliases over a shared engine image; no native game resources.
use crysirror_core::{service::HostServices, state::ClientId};
use crysirror_runtime::Runtime;
use crysirror_scene::ServiceBatch;
use crysirror_wgpu::{Gpu, Renderer};
use serde_json::json;
use std::sync::Arc;
fn submit(rt: &mut Runtime, batch: serde_json::Value) {
    let batch: ServiceBatch = serde_json::from_value(batch).unwrap();
    rt.host.engine.submit(ClientId(1), &batch).unwrap();
}
fn capture(rt: &mut Runtime, renderer: &mut Renderer) -> image::RgbaImage {
    renderer
        .set_engine_frame(rt.host.engine.frame([16, 4]).unwrap())
        .unwrap();
    renderer
        .capture(&rt.host.scene, &mut rt.assets, [16, 4], [0; 4])
        .unwrap()
}
#[test]
#[ignore = "requires an actual wgpu adapter; execute explicitly"]
fn repeat_mirror_and_default_are_independent_for_the_same_asset() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("assets")).unwrap();
    let file = dir.path().join("project.json");
    std::fs::write(&file,serde_json::to_vec(&json!({"schema":2,"name":"image-sampling","content_revision":"1","canvas":[16,4],"assets":"assets","clients":[{"name":"app","adapter":"crysirror-script-v1","game":"fixture"}]})).unwrap()).unwrap();
    let mut rt = Runtime::load(&file, &dir.path().join("state")).unwrap();
    let path = rt
        .host
        .upload_rgba(ClientId(1), 1, 2, 1, &[255, 0, 0, 255, 0, 0, 255, 255])
        .unwrap();
    // Resource creation is owner-published at the normal runtime boundary.
    rt.tick(0,Default::default()).unwrap();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    eprintln!("image sampling GPU: {:?}", gpu.adapter.get_info());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    submit(
        &mut rt,
        json!({"layers":[{"op":"put","layer":{"id":1,"rect":[0,0,8,4],"paint":{"kind":"image","asset":path.relative()}}},{"op":"put","layer":{"id":2,"rect":[8,0,8,4],"paint":{"kind":"image","asset":path.relative()},"uv":[0,0,2,1],"sampling":{"address_u":"repeat"}}}]}),
    );
    let output = capture(&mut rt, &mut renderer);
    assert!(
        output.get_pixel(0, 1)[0] > 250 && output.get_pixel(0, 1)[2] < 3,
        "default sampler changed: {:?}",
        output.get_pixel(0, 1)
    );
    assert!(output.get_pixel(7, 1)[2] > 250);
    for x in 0..4 {
        let a = output.get_pixel(8 + x, 1).0;
        let b = output.get_pixel(12 + x, 1).0;
        for (a, b) in a.into_iter().zip(b) {
            assert!(a.abs_diff(b) <= 2, "repeat period differs at {x}: {a} {b}");
        }
    }
    submit(
        &mut rt,
        json!({"layers":[{"op":"remove","id":1},{"op":"put","layer":{"id":2,"rect":[0,0,16,4],"paint":{"kind":"image","asset":path.relative()},"uv":[0,0,2,1],"sampling":{"address_u":"mirror_repeat"}}}]}),
    );
    let mirrored = capture(&mut rt, &mut renderer);
    for x in 0..8 {
        let a = mirrored.get_pixel(x, 1).0;
        let b = mirrored.get_pixel(15 - x, 1).0;
        for (a, b) in a.into_iter().zip(b) {
            assert!(a.abs_diff(b) <= 2, "mirror differs at {x}: {a} {b}");
        }
    }
    // Reuse the original image after aliases have populated the cache.
    submit(
        &mut rt,
        json!({"layers":[{"op":"remove","id":2},{"op":"put","layer":{"id":1,"rect":[0,0,8,4],"paint":{"kind":"image","asset":path.relative()}}}]}),
    );
    let again = capture(&mut rt, &mut renderer);
    assert_eq!(again.get_pixel(0, 1), output.get_pixel(0, 1));
    assert_eq!(again.get_pixel(7, 1), output.get_pixel(7, 1));
}

#[test]
#[ignore = "requires an actual wgpu adapter; execute explicitly"]
fn clipped_atlas_views_exclude_guard_pixels_at_fractional_window_scale() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("assets")).unwrap();
    let file = dir.path().join("project.json");
    std::fs::write(&file, serde_json::to_vec(&json!({
        "schema":2,"name":"atlas-clip","content_revision":"1","canvas":[16,12],
        "assets":"assets","clients":[{"name":"app","adapter":"crysirror-script-v1","game":"fixture"}]
    })).unwrap()).unwrap();
    let mut rt = Runtime::load(&file, &dir.path().join("state")).unwrap();
    let mut pixels = vec![0; 8 * 8 * 4];
    for y in 0..8 {
        for x in 0..8 {
            let color = if (2..6).contains(&x) && (2..6).contains(&y) {
                [96, 96, 96, 255]
            } else { [255, 0, 255, 255] };
            pixels[(y * 8 + x) * 4..(y * 8 + x + 1) * 4].copy_from_slice(&color);
        }
    }
    let path = rt.host.upload_rgba(ClientId(1), 1, 8, 8, &pixels).unwrap();
    rt.tick(0, Default::default()).unwrap();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    for format in [wgpu::TextureFormat::Rgba8UnormSrgb, wgpu::TextureFormat::Bgra8UnormSrgb] {
        let mut renderer = Renderer::new(gpu.clone(), format);
        for (rotation, filtered, snapshot) in [(0., false, false), (std::f32::consts::FRAC_PI_2, false, false), (std::f32::consts::FRAC_PI_2, true, false), (0., false, true)] {
            let mut child = json!({"id":2,"parent":1,"rect":[-2,-2,8,8],
                "paint":{"kind":"image","asset":path.relative()}});
            if filtered { child["filter"] = json!({"mono":0.5}); }
            if snapshot {
                child["paint"] = json!({"kind":"snapshot","size":[8,8],"layers":[
                    {"id":10,"rect":[0,0,8,8],"paint":{"kind":"image","asset":path.relative()}}
                ]});
            }
            submit(&mut rt,json!({"layers":[
                {"op":"put","layer":{"id":1,"rect":[8.3,3.3,4,4],"clip":[0,0,4,4],
                    "transform":{"rotate":rotation},"paint":{"kind":"solid","color":[0,0,0,0]}}},
                {"op":"put","layer":child}
            ]}));
            renderer.set_engine_frame(rt.host.engine.frame([16,12]).unwrap()).unwrap();
            let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("fractional atlas clip"), size: wgpu::Extent3d {width:37,height:29,depth_or_array_layers:1},
                mip_level_count:1, sample_count:1, dimension:wgpu::TextureDimension::D2, format,
                usage:wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC, view_formats:&[],
            });
            renderer.render(&rt.host.scene,&mut rt.assets,crysirror_wgpu::RenderTarget {
                view:&texture.create_view(&Default::default()),size:[37,29],
            },[16,12],[0,0,0,255]).unwrap();
            let output=renderer.read_texture(&texture,37,29).unwrap();
            let mut content=0;
            for pixel in output.pixels() {
                assert!(pixel[0].abs_diff(pixel[1])<=2 && pixel[2].abs_diff(pixel[1])<=2,
                    "atlas guard leaked: {pixel:?}, rotation={rotation}, filtered={filtered}, format={format:?}");
                content+=usize::from(pixel[1]>30);
            }
            assert!(content>30,"clipped image disappeared");
        }
    }
}

#[test]
#[ignore = "requires an actual wgpu adapter"]
fn layer_filters_sample_the_same_image_across_program_and_uniform_changes() {
    use crysirror_scene::layer::{
        LayerProgram,
        filters::{Displacement, EdgeWave, ScreenFilter, WaveGrid},
    };
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("assets")).unwrap();
    let file = root.path().join("project.json");
    let project = json!({
        "schema": 2, "name": "filters", "content_revision": "1",
        "canvas": [16,4], "assets": "assets",
        "clients": [{"name":"app","adapter":"crysirror-script-v1","game":"fixture"}]
    });
    std::fs::write(&file, serde_json::to_vec(&project).unwrap()).unwrap();
    let mut rt = Runtime::load(&file, &root.path().join("state")).unwrap();
    let bars = image::RgbaImage::from_fn(16, 4, |x, _| image::Rgba(match x {
        0..=5 => [0, 0, 0, 255],
        6..=10 => [255, 0, 0, 255],
        _ => [0, 255, 0, 255],
    }));
    let path = rt.host.upload_rgba(ClientId(1), 1, 16, 4, bars.as_raw()).unwrap();
    rt.tick(0, Default::default()).unwrap();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    let size = [16.0, 4.0];
    let mut draw = |program: LayerProgram| {
        submit(&mut rt, json!({"layers":[{"op":"put","layer":{
            "id":1, "rect":[0,0,16,4], "paint":{"kind":"image","asset":path.relative()},
            "filter":{"program":program}
        }}]}));
        capture(&mut rt, &mut renderer)
    };
    let blocks = draw(Displacement::Squares(8.0).layer_program(size));
    assert_eq!(blocks.get_pixel(6, 2).0, [0, 0, 0, 255]);
    assert_eq!(blocks.get_pixel(9, 2).0, [0, 255, 0, 255]);
    let mask = draw(ScreenFilter::Silhouette.layer_program(size));
    assert_eq!(mask.get_pixel(1, 2).0, [0; 4]);
    assert_eq!(mask.get_pixel(7, 2).0, [255; 4]);
    let grid = WaveGrid { columns: 4, rows: 3 };
    let wave = EdgeWave { edges: 2, amplitude: 16.0, ..Default::default() };
    let stretched = draw(grid.layer_program(size, [wave]));
    assert_eq!(stretched.get_pixel(14, 2).0, [255, 0, 0, 255]);
    let plain = draw(grid.layer_program(size, []));
    assert_eq!(plain.get_pixel(14, 2).0, [0, 255, 0, 255]);
    use crysirror_scene::layer::filters::WipeOrigin;
    for (origin, progress, expected) in [
        (WipeOrigin::Bottom, 0., [0; 4]),
        (WipeOrigin::Bottom, 1. / 6., [0, 0, 0, 127]),
        (WipeOrigin::Bottom, 0.5, [0, 128, 255, 255]),
        (WipeOrigin::Top, 0.5, [255, 255, 128, 0]),
        (WipeOrigin::Bottom, 1., [255; 4]),
    ] {
        let wipe = draw(origin.feathered(4, 2, progress).unwrap());
        assert_eq!(std::array::from_fn(|y| wipe.get_pixel(8, y as u32)[3]), expected);
    }
    for (origin, left, right) in [(WipeOrigin::Left, 255, 0), (WipeOrigin::Right, 0, 255)] {
        let wipe = draw(origin.feathered(16, 4, 0.5).unwrap());
        assert_eq!((wipe.get_pixel(0, 2)[3], wipe.get_pixel(15, 2)[3]), (left, right));
    }
}

#[test]
#[ignore = "requires an actual wgpu adapter"]
fn luma_tone_matches_rgb_exponents_before_upper_layers() {
    use crysirror_scene::layer::filters::LumaTone;
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("assets")).unwrap();
    let file = root.path().join("project.json");
    let project = json!({
        "schema":2,"name":"tone","content_revision":"1","canvas":[16,4],"assets":"assets",
        "clients":[{"name":"app","adapter":"crysirror-script-v1","game":"fixture"}]
    });
    std::fs::write(&file, serde_json::to_vec(&project).unwrap()).unwrap();
    let mut rt = Runtime::load(&file, &root.path().join("state")).unwrap();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    let tone = LumaTone {
        weights: [0.299, 0.587, 0.114],
        gain: [0.9, 0.8, 0.75],
        offset: [0.05, 0.0, -0.05],
        exponent: [1.1, 1.2, 1.3],
    };
    assert!(tone.layer_program(f32::NAN).is_err());
    for strength in [0.0, 0.5, 1.0] {
        let program = tone.layer_program(strength).unwrap();
        submit(&mut rt, json!({"layers":[
            {"op":"put","layer":{"id":1,"rect":[0,0,16,4],"order":[0,0],"paint":{"kind":"solid","color":[255,0,0,255]}}},
            {"op":"put","layer":{"id":2,"rect":[0,0,16,4],"order":[1,0],"paint":{"kind":"backdrop"},"filter":{"program":program}}},
            {"op":"put","layer":{"id":3,"rect":[12,0,4,4],"order":[2,0],"paint":{"kind":"solid","color":[0,255,0,255]}}}
        ]}));
        let image = capture(&mut rt, &mut renderer);
        assert_eq!(image.get_pixel(14,2).0, [0,255,0,255]);
        let actual = image.get_pixel(4,2).0;
        for i in 0..3 {
            let base = if i == 0 { 1. } else { 0. };
            let target = (0.299 * tone.gain[i] + tone.offset[i]).powf(tone.exponent[i]);
            let expected = ((base + (target - base) * strength) * 255.).round() as u8;
            assert!(actual[i].abs_diff(expected) <= 2, "strength {strength}, channel {i}, got {actual:?}, wanted {expected}");
        }
        assert_eq!(actual[3], 255);
    }

    // Each channel indexes a different texel. Luma uses the mapped RGB.
    let table: Vec<u8> = (0..=255u8)
        .flat_map(|x| [x / 4 + 1, 192 - x / 2, 96 + x / 2, 255])
        .collect();
    let curve = rt.host.upload_rgba(ClientId(1), 42, 256, 1, &table).unwrap();
    let red = rt.host.upload_rgba(ClientId(1), 43, 1, 1, &[255, 0, 0, 255]).unwrap();
    rt.tick(0, Default::default()).unwrap();
    submit(&mut rt, json!({"layers":[{"op":"remove","id":2}]}));
    for strength in [0.0, 1.0] {
        let program = tone.with_curve(strength, curve.relative()).unwrap();
        submit(&mut rt, json!({"layers":[{"op":"put","layer":{
            "id":1,"rect":[0,0,16,4],"order":[0,0],
            "paint":{"kind":"image","asset":red.relative()},"filter":{"program":program}
        }}]}));
        let image = capture(&mut rt, &mut renderer);
        assert_eq!(image.get_pixel(14, 2).0, [0, 255, 0, 255]);
        let actual = image.get_pixel(4, 2).0;
        let luma = (0.299 * 64. + 0.587 * 192. + 0.114 * 96.) / 255.;
        for (i, base) in [64., 192., 96.].into_iter().enumerate() {
            let target = (luma * tone.gain[i] + tone.offset[i]).powf(tone.exponent[i]);
            let expected = (base + (255. * target - base) * strength).round() as u8;
            assert!(actual[i].abs_diff(expected) <= 2, "got {actual:?}, wanted {expected} at {i}");
        }
        assert_eq!(actual[3], 255);
    }

    // A target color is mixed before luma. The gain table works on bytes
    // and must preserve source alpha even when the result is black.
    let color = [0.2, 0.75, 1., 0.5];
    let strength = 0.625;
    for (lookup, gain, base) in [
        (Some(curve.relative()), [1.; 3], [64., 192., 96.]),
        (None, [0.5, 1., 1.], [127., 0., 0.]),
        (None, [0.; 3], [0.; 3]),
        (None, [2.; 3], [255., 0., 0.]),
    ] {
        let program = tone.with_adjustments(strength, lookup, gain, color).unwrap();
        submit(&mut rt, json!({"layers":[{"op":"put","layer":{
            "id":1,"rect":[0,0,16,4],"order":[0,0],
            "paint":{"kind":"image","asset":red.relative()},"filter":{"program":program}
        }}]}));
        let actual = capture(&mut rt, &mut renderer).get_pixel(4, 2).0;
        let rgb: [f32; 3] = std::array::from_fn(|i| {
            (base[i] / 255.) * (1. - color[3]) + color[i] * color[3]
        });
        let luma = rgb.iter().zip(tone.weights).map(|(x,w)| x*w).sum::<f32>();
        for i in 0..3 {
            let target = (luma * tone.gain[i] + tone.offset[i]).max(0.).powf(tone.exponent[i]);
            let expected = ((rgb[i] + (target - rgb[i]) * strength) * 255.).round() as u8;
            assert!(actual[i].abs_diff(expected) <= 2, "got {actual:?}, wanted {expected} at {i}");
        }
        assert_eq!(actual[3], 255);
    }
    let translucent = rt.host.upload_rgba(ClientId(1), 44, 1, 1, &[255, 127, 63, 128]).unwrap();
    rt.tick(0, Default::default()).unwrap();
    let black = tone.with_adjustments(0., None, [0.; 3], [0.; 4]).unwrap();
    submit(&mut rt, json!({"layers":[{"op":"put","layer":{
        "id":1,"rect":[0,0,16,4],"order":[0,0],
        "paint":{"kind":"image","asset":translucent.relative()},"filter":{"program":black}
    }}]}));
    assert_eq!(capture(&mut rt, &mut renderer).get_pixel(4, 2).0, [0, 0, 0, 128]);
    assert!(tone.with_adjustments(0., None, [-1.; 3], color).is_err());
    assert!(tone.with_adjustments(1., None, [1.; 3], [f32::NAN; 4]).is_err());
}
