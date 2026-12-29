// SPDX-License-Identifier: MPL-2.0
//! Persistent, windowless attachments for integrated runtime workers.
//! The worker submits native passes. Only complete RGBA frames cross the
//! current HostServices boundary, never a device or borrowed texture view.
use crate::{Gpu, frame_history};
use anyhow::{Result, ensure};
pub struct EmbeddedTarget {
    pub instance: wgpu::Instance,
    pub gpu: Gpu,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}
impl EmbeddedTarget {
    pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
    pub async fn request(size: [u32; 2]) -> Result<Self> {
        let instance = wgpu::Instance::default();
        let gpu = Gpu::request(&instance, None).await?;
        let texture = Self::allocate(&gpu, size)?;
        let view = texture.create_view(&Default::default());
        Ok(Self {
            instance,
            gpu,
            texture,
            view,
        })
    }
    fn allocate(gpu: &Gpu, [width, height]: [u32; 2]) -> Result<wgpu::Texture> {
        let max = gpu.device.limits().max_texture_dimension_2d;
        ensure!(
            (1..=max).contains(&width)
                && (1..=max).contains(&height)
                && u64::from(width) * u64::from(height) <= 16 * 1024 * 1024,
            "embedded framebuffer budget"
        );
        Ok(gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("integrated engine output"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: Self::FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        }))
    }
    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }
    pub fn resize(&mut self, size: [u32; 2]) -> Result<bool> {
        if size == [self.texture.width(), self.texture.height()] {
            return Ok(false);
        }
        self.texture = Self::allocate(&self.gpu, size)?;
        self.view = self.texture.create_view(&Default::default());
        Ok(true)
    }
    pub fn capture(&self) -> Result<image::RgbaImage> {
        frame_history::read_texture(
            &self.gpu,
            &self.texture,
            self.texture.width(),
            self.texture.height(),
        )
    }
    pub fn render(
        &self,
        encode: impl FnOnce(&wgpu::TextureView, &mut wgpu::CommandEncoder) -> Result<()>,
    ) -> Result<image::RgbaImage> {
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        encode(&self.view, &mut encoder)?;
        self.gpu.queue.submit([encoder.finish()]);
        self.capture()
    }
}
