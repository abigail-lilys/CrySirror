// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. https://mozilla.org/MPL/2.0/.
//! GPU scanline transition programs agree with the CPU reference tables.
use crysirror_core::state::ClientId;
use crysirror_image::scanline_transition::{self as st, LayerBlend, Program};
use crysirror_runtime::Runtime;
use crysirror_scene::ServiceBatch;
use crysirror_wgpu::{Gpu, Renderer};
use serde_json::json;
use std::sync::Arc;

fn submit(rt: &mut Runtime, layers: serde_json::Value) {
    let batch: ServiceBatch = serde_json::from_value(json!({"layers":layers})).unwrap();
    rt.host.engine.submit(ClientId(1), &batch).unwrap();
}
fn put(id: u32, parent: Option<u32>, order: i32, rect: [u32; 4], color: [u8; 4], visible: bool) -> serde_json::Value {
    json!({"op":"put","layer":{"id":id,"parent":parent,"order":[0,order],"rect":rect,"visible":visible,"paint":{"kind":"solid","color":color}}})
}
const W: u32 = 80;
const H: u32 = 70;
/// Old input: red with a green vertical bar; new input: blue with a yellow
/// horizontal bar (ARGB words for the CPU reference).
fn inputs() -> (Vec<u32>, Vec<u32>) {
    let mut a = vec![0xffff0000; (W * H) as usize];
    let mut b = vec![0xff0000ff; (W * H) as usize];
    for y in 0..H {
        for x in 0..W {
            if (20..36).contains(&x) {
                a[(y * W + x) as usize] = 0xff00ff00;
            }
            if (10..30).contains(&y) {
                b[(y * W + x) as usize] = 0xffffff00;
            }
        }
    }
    (a, b)
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn scanline_programs_match_the_cpu_reference() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("assets")).unwrap();
    let project = root.path().join("project.json");
    std::fs::write(&project, serde_json::to_vec(&json!({
        "schema":2,"name":"scanline","content_revision":"1","canvas":[W,H],"assets":"assets",
        "clients":[{"name":"app","adapter":"crysirror-script-v1","game":"fixture"}]
    })).unwrap()).unwrap();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let (a, b) = inputs();
    let programs = [
        Program::Wave { max_h: 12, max_omega: 0.2, bg1: 0xff000000, bg2: 0xffffffff, wave_type: 0, blend: LayerBlend::Opaque },
        Program::Mosaic { max_size: 16 },
        Program::Turn { bg: 0xff000000 },
        Program::RotateZoom { factor: 1.0, target_factor: 1.0, accel: 0.0, twist: 2.0, twist_accel: -2.0, center: [40, 35], fix_src1: true },
        Program::RotateSwap { bg: 0xff202020, twist: 1.0 },
        Program::Ripple { center: [40, 35], width: 32, roundness: 1.0, speed: 6.0, max_drift: 12 },
        Program::ScanLine,
        Program::RgbFade { delay: [200, 0, 100, 0] },
        Program::Spin { type1: 0, type2: 1 },
    ];
    for program in programs {
        for elapsed in [300u64, 650] {
            let mut rt = Runtime::load(&project, &root.path().join(format!("state{elapsed}"))).unwrap();
            let mut renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
            submit(&mut rt, json!([
                put(1, None, 0, [0,0,W,H], [255,0,0,255], true),
                put(2, Some(1), 1, [20,0,16,H], [0,255,0,255], true),
                put(3, None, 2, [0,0,W,H], [0,0,255,255], false),
                put(4, Some(3), 3, [0,10,W,20], [255,255,0,255], true),
                {"op":"begin_crossfade_effect","id":1,"source":3,"duration_ms":1000,
                 "effect":{"kind":"scanline","program":serde_json::to_value(&program).unwrap()}}
            ]));
            rt.tick(elapsed, Default::default()).unwrap();
            renderer.set_engine_frame(rt.host.engine.frame([W, H]).unwrap()).unwrap();
            let image = renderer.capture(&rt.host.scene, &mut rt.assets, [W, H], [0; 4]).unwrap();
            let frame = program.frame(elapsed, 1000, [W, H]).unwrap();
            let mut expected = vec![0; (W * H) as usize];
            st::apply(&frame, &a, &b, &mut expected).unwrap();
            let mut bad = 0;
            for y in 0..H {
                for x in 0..W {
                    let e = expected[(y * W + x) as usize];
                    let want = [(e >> 16) as u8, (e >> 8) as u8, e as u8, (e >> 24) as u8];
                    let got = image.get_pixel(x, y).0;
                    // Fully transparent results have no colour to compare.
                    let close = if want[3] == 0 {
                        got[3] == 0
                    } else {
                        want.iter().zip(got).all(|(w, g)| w.abs_diff(g) <= 2)
                    };
                    if !close {
                        if bad < 4 {
                            eprintln!("{program:?} t={elapsed} ({x},{y}) want {want:?} got {got:?}");
                        }
                        bad += 1;
                    }
                }
            }
            assert_eq!(bad, 0, "{program:?} at {elapsed} ms");
        }
    }
}
