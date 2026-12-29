// SPDX-License-Identifier: MPL-2.0
//! Count actual pipeline requests without requiring console hardware or a GPU.
use crysirror_wgpu::{Gpu, Renderer};
use crysirror_wgpu_deko3d::{
    driver::{Driver, Null},
    library::{Program, ShaderLibrary, Stage},
};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Requests(Mutex<(usize, usize)>);

impl ShaderLibrary for Requests {
    fn program(
        &self,
        driver: &dyn Driver,
        source: &str,
        _: &str,
        entry: Option<&str>,
        stage: Stage,
        _: &[(&str, f64)],
    ) -> Result<Arc<Program>, String> {
        // Each render pipeline requests exactly one vertex program. Exclude
        // vs_plain, which shares the quad module but composites traced rays.
        if stage == Stage::Vertex {
            let mut counts = self.0.lock().unwrap();
            if entry == Some("vs_main") && source.contains("fn fs_stored(") {
                counts.0 += 1;
            } else if source.contains("fn fs_destination_covered(") {
                counts.1 += 1;
            }
        }
        Ok(Arc::new(Program {
            shader: driver.shader(&[]),
            reflection: Default::default(),
        }))
    }
}

#[test]
fn startup_is_sparse_but_offline_capture_is_exhaustive_and_idempotent() {
    let requests = Arc::new(Requests::default());
    let backend = crysirror_wgpu_deko3d::Gpu::new(Arc::new(Null::default()), requests.clone());
    let gpu = Arc::new(Gpu {
        adapter: backend.adapter,
        device: backend.device,
        queue: backend.queue,
    });
    let renderer = Renderer::new(gpu.clone(), wgpu::TextureFormat::Rgba8UnormSrgb);
    assert_eq!(*requests.0.lock().unwrap(), (1, 0));
    renderer.prewarm_layer_pipelines();
    assert_eq!(*requests.0.lock().unwrap(), (35, 116));
    renderer.prewarm_layer_pipelines();
    assert_eq!(*requests.0.lock().unwrap(), (35, 116));

    let surface = Renderer::new_for_surface(gpu, wgpu::TextureFormat::Rgba8Unorm);
    assert_eq!(*requests.0.lock().unwrap(), (36, 116));
    surface.prewarm_layer_pipelines();
    assert_eq!(*requests.0.lock().unwrap(), (70, 232));
}
