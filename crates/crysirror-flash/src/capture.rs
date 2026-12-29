// SPDX-License-Identifier: MPL-2.0
//! Shared Ruffle offscreen setup and readback used by active and inline controls.
use crysirror_image::ImageSurface;
#[cfg(not(any(target_os = "vita", target_os = "horizon")))]
use ruffle_render_wgpu::backend::{
    WgpuRenderBackend, create_wgpu_instance, request_adapter_and_device,
};
#[cfg(not(any(target_os = "vita", target_os = "horizon")))]
use ruffle_render_wgpu::{descriptors::Descriptors, target::TextureTarget, wgpu};
use std::{
    any::Any,
    sync::{Arc, Mutex},
};

type RufflePlayer = Arc<Mutex<ruffle_core::Player>>;
#[cfg(not(any(target_os = "vita", target_os = "horizon")))]
pub fn new_descriptors() -> Result<Arc<Descriptors>, String> {
    // The web cannot block on adapter/device creation; Flash controls
    // fail to load there instead.
    #[cfg(target_arch = "wasm32")]
    return Err("Flash is not available in the web build".into());
    #[cfg(not(target_arch = "wasm32"))]
    {
        let backends = wgpu::Backends::all();
        let instance = create_wgpu_instance(backends, wgpu::BackendOptions::default(), None);
        let (adapter, device, queue) = pollster::block_on(request_adapter_and_device(
            backends,
            &instance,
            None,
            wgpu::PowerPreference::HighPerformance,
        ))
        .map_err(|error| error.to_string())?;
        Ok(Arc::new(Descriptors::new(instance, adapter, device, queue)))
    }
}

#[cfg(target_arch = "wasm32")]
pub fn capture_player_frame(_: &RufflePlayer) -> Option<ImageSurface> {
    None
}

#[cfg(not(target_arch = "wasm32"))]
pub fn capture_player_frame(player: &RufflePlayer) -> Option<ImageSurface> {
    let mut player = player.lock().ok()?;
    player.render();
    #[cfg(any(feature = "software", target_os = "vita", target_os = "horizon"))]
    if let Some(cpu) = <dyn Any>::downcast_mut::<crate::software::Renderer>(player.renderer_mut()) {
        return cpu.capture();
    }
    #[cfg(any(target_os = "vita", target_os = "horizon"))]
    return None;
    #[cfg(not(any(target_os = "vita", target_os = "horizon")))]
    {
        let renderer =
            <dyn Any>::downcast_mut::<WgpuRenderBackend<TextureTarget>>(player.renderer_mut())?;
        let image = renderer.capture_frame()?;
        Some(ImageSurface {
            width: image.width(),
            height: image.height(),
            rgba: image.into_raw(),
        })
    }
}

pub fn panic_message(payload: Box<dyn Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "non-string panic payload".to_string()
    }
}
