// SPDX-License-Identifier: MPL-2.0
//! Depth and winding-count stencil attachments for CPU primitive passes.
use anyhow::{Result, ensure};
use crysirror_image::{
    ImageSurface,
    clip_triangle::{Cull, Vertex, rasterize},
    rgba_len,
};
use glam::{Mat4, Vec3};

#[derive(Default)]
pub struct DepthStencil {
    size: [u32; 2],
    pub(crate) depth: Vec<f32>,
    stencil: Vec<i32>,
    pub triangles: u64,
}
impl DepthStencil {
    pub fn resize(&mut self, size: [u32; 2]) -> Result<()> {
        let n = rgba_len(size[0], size[1])? / 4;
        ensure!(n <= 16 * 1024 * 1024, "depth attachment too large");
        if self.size != size {
            self.size = size;
            self.depth = vec![1.; n];
            self.stencil.clear();
            self.triangles = 0;
        }
        Ok(())
    }
    pub fn clear_depth(&mut self) {
        self.depth.fill(1.);
    }
    pub fn clear_stencil(&mut self) {
        self.stencil.fill(0);
    }
    pub fn volume(&mut self, vp: Mat4, faces: &[[[f32; 3]; 3]], fail: bool) -> Result<()> {
        ensure!(
            vp.is_finite() && faces.len() <= 524288 && !self.depth.is_empty(),
            "invalid stencil volume"
        );
        self.stencil.resize(self.depth.len(), 0);
        let [w, h] = self.size.map(|v| v as usize);
        for tri in faces {
            let clip = tri.map(|p| Vertex::<0> {
                clip: (vp * Vec3::from(p).extend(1.)).to_array(),
                attributes: [],
            });
            for (cull, sign) in [(Cull::Clockwise, 1), (Cull::CounterClockwise, -1)] {
                rasterize(clip, w, h, cull, |i, z, _, _, _| {
                    if (z > self.depth[i] + 1e-6) == fail {
                        self.stencil[i] = self.stencil[i].saturating_add(sign)
                    }
                });
            }
        }
        Ok(())
    }
    /// Closed prisms from light-facing triangles. Opposite interior walls
    /// cancel in the signed stencil, including across UV seams.
    pub fn extrude(
        &mut self,
        vp: Mat4,
        faces: &[[[f32; 3]; 3]],
        light: Vec3,
        distance: f32,
        fail: bool,
    ) -> Result<()> {
        ensure!(
            light.is_finite() && distance.is_finite() && distance > 0. && faces.len() <= 65536,
            "invalid extrusion"
        );
        let mut volume = Vec::new();
        for f in faces {
            let [a, b, c] = f.map(Vec3::from);
            if (b - a).cross(c - a).dot(light - a) <= 0. {
                continue;
            }
            let far = f.map(|p| {
                let v = Vec3::from(p);
                (v + (v - light).normalize_or_zero() * distance).to_array()
            });
            volume.push(*f);
            volume.push([far[2], far[1], far[0]]);
            for i in 0..3 {
                let j = (i + 1) % 3;
                volume.extend([[f[j], f[i], far[i]], [far[i], far[j], f[j]]]);
            }
        }
        self.volume(vp, &volume, fail)
    }
    pub fn shade(
        &mut self,
        image: &mut ImageSurface,
        offset: [u32; 2],
        corners: [[u8; 4]; 4],
        clear: bool,
    ) -> Result<()> {
        image.validate()?;
        let [w, h] = self.size;
        ensure!(
            offset[0].saturating_add(w) <= image.width
                && offset[1].saturating_add(h) <= image.height,
            "invalid stencil viewport"
        );
        for (i, n) in self.stencil.iter_mut().enumerate() {
            if *n == 0 {
                continue;
            }
            let x = i as u32 % w;
            let y = i as u32 / w;
            let u = (x as f32 + 0.5) / w as f32;
            let v = (y as f32 + 0.5) / h as f32;
            let color = std::array::from_fn(|c| {
                let [a, b, d, e] = corners.map(|p| p[c] as f32 / 255.);
                (a * (1. - u) + b * u) * (1. - v) + (d * (1. - u) + e * u) * v
            });
            let j = ((offset[1] + y) * image.width + offset[0] + x) as usize * 4;
            crysirror_image::gpu_raster::blend_pixel(
                &mut image.rgba[j..j + 4],
                color,
                crysirror_image::gpu_raster::canvas_blend(2),
            );
            if clear {
                *n = 0;
            }
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stencil_winding_depth_and_clear() -> Result<()> {
        let mut ds = DepthStencil::default();
        ds.resize([8, 8])?;
        let t = [[-1., -1., 0.], [1., -1., 0.], [-1., 1., 0.]];
        let mut dst = ImageSurface {
            width: 8,
            height: 8,
            rgba: vec![255; 256],
        };
        ds.volume(Mat4::IDENTITY, &[t], false)?;
        ds.shade(&mut dst, [0; 2], [[0, 0, 0, 255]; 4], true)?;
        assert!(dst.rgba.chunks_exact(4).any(|p| p[0] == 0));
        assert!(ds.stencil.iter().all(|&x| x == 0));
        ds.volume(Mat4::IDENTITY, &[t, [t[2], t[1], t[0]]], false)?;
        assert!(ds.stencil.iter().all(|&x| x == 0));
        Ok(())
    }
}
