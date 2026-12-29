// SPDX-License-Identifier: MPL-2.0
//! Run the shared renderer through the deko3d backend with the null driver
//! and record every shader module/entry it creates:
//!   cargo run --release -p crysirror-wgpu-deko3d --example capture -- OUT PROJECT.json [FRAMES]...
//! `--effekseer-programs` in place of a project draws projected-mesh parts
//! with Effekseer's fixed unlit and lit programs (`crysirror_effekseer::
//! shaders`) in every depth mode, so their modules are cooked too.
use crysirror_core::service::InputFrame;
use crysirror_wgpu_deko3d::{driver::Null, library::Capture, Gpu};
use std::sync::Arc;

fn main() {
    let mut args = std::env::args().skip(1);
    let out = args.next().expect("usage: capture OUT PROJECT.json [FRAMES]");
    let projects: Vec<String> = args.collect();
    let gpu = Gpu::new(Arc::new(Null::default()), Arc::new(Capture::new(&out)));
    let gpu = Arc::new(crysirror_wgpu::Gpu { adapter: gpu.adapter.clone(), device: gpu.device.clone(), queue: gpu.queue.clone() });
    let mut renderer = crysirror_wgpu::Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
    renderer.prewarm_layer_pipelines();
    println!("renderer created");
    for project in projects {
        if project == "--effekseer-programs" {
            effekseer_programs(&mut renderer);
            continue;
        }
        let state = std::env::temp_dir().join(format!("crysirror-capture-{}", std::process::id()));
        let mut rt = crysirror_runtime::Runtime::load(std::path::Path::new(&project), &state).expect("load project");
        for frame in 0..3 {
            rt.tick(if frame == 0 { 0 } else { 16 }, InputFrame::default()).expect("tick");
        }
        renderer.set_scene3d(rt.project.scene3d.as_ref()).unwrap();
        renderer.set_pbr_scene(rt.render_pbr().unwrap()).unwrap();
        renderer.set_engine_frame(rt.host.engine.frame(rt.project.canvas).unwrap()).unwrap();
        let pixels = renderer.capture(&rt.host.scene, &mut rt.assets, rt.project.canvas, rt.project.background).expect("capture");
        println!("{project}: captured {}x{}", pixels.width(), pixels.height());
    }
}

/// Projected-mesh layers over Effekseer's fixed programs, untested, tested
/// and tested with writes, into the frame.
fn effekseer_programs(renderer: &mut crysirror_wgpu::Renderer) {
    use crysirror_effekseer::shaders::{LIT, LIT_VARYINGS, UNLIT, UNLIT_VARYINGS};
    use crysirror_core::state::ClientId;
    use serde_json::json;
    let dir = std::env::temp_dir().join(format!("crysirror-capture-efk-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    let file = dir.join("project.json");
    std::fs::write(&file, serde_json::to_vec(&json!({"schema":2,"name":"effekseer programs","content_revision":"1","canvas":[16,16],"assets":"assets","clients":[{"name":"app","adapter":"crysirror-script-v1","game":"fixture"}]})).unwrap()).unwrap();
    let mut rt = crysirror_runtime::Runtime::load(&file, &dir.join("state")).expect("load project");
    rt.tick(0, InputFrame::default()).expect("tick");
    let mut parts = Vec::new();
    for (glsl, names, images) in [(UNLIT, &UNLIT_VARYINGS[..], 1), (LIT, &LIT_VARYINGS[..], 2)] {
        for (test, write) in [(false, false), (true, false), (true, true)] {
            let v = |x: f32, y: f32| json!({"position": [x, y, 0.5, 1.0], "uv": [0.0, 0.0], "color": [1.0, 1.0, 1.0, 1.0], "varyings": vec![[1.0f32; 4]; names.len()]});
            parts.push(json!({
                "vertices": [v(0., 0.), v(16., 0.), v(16., 16.)],
                "indices": [0, 1, 2],
                "program": {"glsl": glsl, "varyings": names, "params": vec![0u32; if images == 2 { 12 } else { 0 }], "images": vec![json!({"asset": null}); images]},
                "depth_test": test,
                "depth_write": write,
            }));
        }
    }
    let batch: crysirror_scene::ServiceBatch = serde_json::from_value(json!({"layers": [{"op": "put", "layer": {"id": 1, "rect": [0, 0, 16, 16], "paint": {"kind": "projected_mesh", "frame": {"size": [16.0, 16.0], "parts": parts}}}}]})).unwrap();
    rt.host.engine.submit(ClientId(1), &batch).expect("submit");
    renderer.set_engine_frame(rt.host.engine.frame([16, 16]).unwrap()).unwrap();
    renderer.capture(&rt.host.scene, &mut rt.assets, [16, 16], [0; 4]).expect("capture");
    println!("--effekseer-programs: captured");
}
