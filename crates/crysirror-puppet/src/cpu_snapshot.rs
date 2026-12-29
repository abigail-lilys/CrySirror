// SPDX-License-Identifier: MPL-2.0
//! Device-free captures of immutable engine mesh declarations and RGBA resources.
//! This is a bounded CPU reference for the ordinary PuppetFrame blend contract
//! (including clipping masks), independent of native VMs. No legacy rasterizer is embedded here.
use crate::{PartBlend, PuppetFrame};
use anyhow::{Result, ensure};
use crysirror_image::{ImageSurface, rgba_len};
use std::sync::Arc;
mod quad;
mod mosaic;

#[derive(Clone)]
pub struct SnapshotTexture {
    pub size: [u32; 2],
    /// Straight RGBA8, with sRGB colour channels and linear coverage.
    pub rgba: Arc<[u8]>,
}
impl SnapshotTexture {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            rgba_len(self.size[0], self.size[1])? == self.rgba.len(),
            "snapshot texture byte length"
        );
        Ok(())
    }
}
/// Immutable, worker-safe input. Captures remain valid after the owner replaces
/// a texture: resources are immutable Arc allocations, not GPU/device pointers.
#[derive(Clone)]
pub struct MeshSnapshot {
    frame: Arc<PuppetFrame>,
    textures: Arc<[SnapshotTexture]>,
    mosaic: Option<mosaic::Mosaic>,
    cached: Option<([u32; 2], Arc<ImageSurface>)>,
}
impl MeshSnapshot {
    pub fn new(frame: PuppetFrame, textures: Vec<SnapshotTexture>) -> Result<Self> {
        frame.validate()?;

        ensure!(
            frame.textures.len() == textures.len(),
            "snapshot texture table mismatch"
        );
        let mut bytes = 0usize;
        for texture in &textures {
            texture.validate()?;
            bytes = bytes
                .checked_add(texture.rgba.len())
                .ok_or_else(|| anyhow::anyhow!("snapshot texture overflow"))?;
        }
        ensure!(bytes <= 256 * 1024 * 1024, "snapshot texture budget");
        for part in &frame.parts {
            ensure!(
                part.masks.iter().all(|m| *m < frame.parts.len()) && (!part.invert_mask || !part.masks.is_empty()),
                "malformed snapshot clipping masks"
            );
            ensure!(
                part.colors
                    .iter()
                    .all(|c| c[..3].iter().all(|v| (0.0..=16.0).contains(v))
                        && (0.0..=1.0).contains(&c[3])),
                "snapshot colour range"
            );
        }
        Ok(Self {
            frame: Arc::new(frame),
            textures: textures.into(),
            mosaic: None,
            cached: None,
        })
    }
    /// Sample the preceding stored-colour framebuffer for tagged geometry.
    pub fn with_mosaic(mut self, ids: Arc<std::collections::BTreeSet<String>>, cell:[f32;2]) -> Result<Self> {
        ensure!(self.frame.stored_rgb && cell.iter().all(|v|v.is_finite() && *v>=1. && *v<=1e8), "invalid stored-colour mosaic");
        self.mosaic=Some(mosaic::Mosaic{ids,cell});
        self.cached=None;
        Ok(self)
    }
    /// The background contains premultiplied RGBA8 in draw order. Only
    /// destination-sampling meshes consume it. The returned image excludes it.
    pub fn render_over(&self,size:[u32;2], background:&[u8], check:&dyn Fn()->Result<()>) -> Result<ImageSurface> {
        ensure!(background.len()==rgba_len(size[0],size[1])?, "snapshot background size");
        self.render_target(size,check,true,Some(background))
    }
    /// Blocking offline convenience. Live hosts should execute `render` on a
    /// bounded worker and publish that product at their dependency boundary.
    pub fn capture(&mut self, size: [u32; 2]) -> Result<Arc<ImageSurface>> {
        if let Some((old, image)) = &self.cached {
            if *old == size {
                return Ok(image.clone());
            }
        }
        let image = Arc::new(self.render(size, &|| Ok(()))?);
        self.cached = Some((size, image.clone()));
        Ok(image)
    }
    /// Pure worker execution; cancellation is checked between rows. A caller
    /// owns this immutable input and publishes only its matching completion.
    pub fn render(&self, size: [u32; 2], check: &dyn Fn() -> Result<()>) -> Result<ImageSurface> {
        self.render_inner(size, check, true)
    }
    fn render_inner(
        &self,
        size: [u32; 2],
        check: &dyn Fn() -> Result<()>,
        rectangles: bool,
    ) -> Result<ImageSurface> {
        self.render_target(size, check, rectangles, None)
    }
    fn render_target(&self, size:[u32;2], check:&dyn Fn()->Result<()>, rectangles:bool, background:Option<&[u8]>) -> Result<ImageSurface> {
        let bytes = rgba_len(size[0], size[1])?;
        ensure!(
            bytes <= 48 * 1024 * 1024,
            "snapshot target working-memory budget"
        );
        if !self.frame.layers.is_empty() {
            // Resolve offscreen dependencies in postorder on the same worker.
            // Count the whole tree before allocating any flattened surfaces.
            fn count_layers(f:&PuppetFrame)->usize {
                f.layers.len()+f.layers.iter().map(count_layers).sum::<usize>()
            }
            ensure!(count_layers(&self.frame)<=128 && count_layers(&self.frame)<=128*1024*1024/bytes,
                "snapshot offscreen layer budget");
            let mut flat=(*self.frame).clone();
            let mut textures=self.textures.to_vec();
            for (i,layer) in std::mem::take(&mut flat.layers).into_iter().enumerate(){
                check()?;
                let mut child=Self::new(layer,self.textures.to_vec())?;
                child.mosaic=self.mosaic.clone();
                let image=child.render_inner(size,check,rectangles)?;
                textures.push(SnapshotTexture{size,rgba:image.rgba.into()});
                flat.textures.push(format!("offscreen-{i}"));
            }
            for p in &mut flat.parts {
                if p.texture as usize>=self.textures.len(){
                    for (uv,point) in p.uvs.iter_mut().zip(&p.positions){
                        *uv=[point[0]/flat.size[0],point[1]/flat.size[1]];
                    }
                }
            }
            let mut snapshot=Self::new(flat,textures)?;
            snapshot.mosaic=self.mosaic.clone();
            return snapshot.render_target(size,check,rectangles,background);
        }
        let mut target = vec![[0f32; 4]; bytes / 4];
        let transfer = crysirror_image::color::srgb8_transfer();
        let table: [f32; 256] = std::array::from_fn(|i| {
            if self.frame.stored_rgb { i as f32 / 255. } else { transfer.decode(i as u8) }
        });
        let scale = [
            size[0] as f32 / self.frame.size[0],
            size[1] as f32 / self.frame.size[1],
        ];
        let mut work = 0u64;
        // Clipping-mask coverage by mask set: the union of the masks' drawn
        // alpha, cut at 0.5 like the stencil unless `coverage_masks`.
        let mut masks: std::collections::HashMap<Vec<usize>, Arc<Vec<f32>>> = std::collections::HashMap::new();
        for part in &self.frame.parts {
            check()?;
            if !part.visible || (part.sample_alpha(0.) == 0. && part.colors.iter().all(|c| c[3] == 0.)) {
                continue;
            }
            let mask = if part.masks.is_empty() {
                None
            } else {
                let cached = masks.get(&part.masks).cloned();
                let m = match cached {
                    Some(m) => m,
                    None => {
                        let m = Arc::new(self.mask_coverage(&part.masks, size, scale, &table, &mut work, check)?);
                        masks.insert(part.masks.clone(), m.clone());
                        m
                    }
                };
                Some((m, part.invert_mask))
            };
            let texture = &self.textures[part.texture as usize];
            let mosaic = if let Some(m)=self.mosaic.as_ref().filter(|m|m.ids.contains(&part.id)) {
                let Some(region)=crate::BackdropRegion::clipped(&part.positions,scale,[0.;2],size,1,false) else {continue};
                Some(mosaic::Grid::capture(&target,background,size,region,m.cell,&mut work,check)?)
            } else {None};
            let grid = match part.blend.pixel_cell(size[0]) {
                Some(1) => continue,
                Some(cell) => {
                    let Some(bounds) = crate::BackdropRegion::clipped(&part.positions, scale, [0.; 2], size, cell, self.frame.stored_rgb) else {
                        continue;
                    };
                    Some(PixelGrid::capture(&target, size[0], bounds,
                        cell, self.frame.stored_rgb, check)?)
                }
                None => None,
            };
            if rectangles && mosaic.is_none() && part.alpha_transfer.is_none() && grid.is_none() && mask.is_none()
                && quad::render(
                    part,
                    texture,
                    scale,
                    size,
                    &table,
                    self.frame.stored_rgb,
                    &mut target,
                    &mut work,
                    check,
                )?
            {
                continue;
            }
            for triangle in part.indices.chunks_exact(3) {
                let mut ids = [
                    triangle[0] as usize,
                    triangle[1] as usize,
                    triangle[2] as usize,
                ];
                let mut p = ids.map(|i| {
                    [
                        part.positions[i][0] * scale[0],
                        part.positions[i][1] * scale[1],
                    ]
                });
                let mut area = edge(p[0], p[1], p[2]);
                ensure!(
                    p.iter().flatten().all(|v| v.is_finite()) && area.is_finite(),
                    "snapshot transformed coordinate range"
                );
                if area.abs() < 1e-8 {
                    continue;
                }
                if area < 0. {
                    ids.swap(1, 2);
                    p.swap(1, 2);
                    area = -area;
                }
                let lo = [
                    p.iter()
                        .map(|p| p[0])
                        .fold(f32::INFINITY, f32::min)
                        .floor()
                        .max(0.)
                        .min(size[0] as f32) as u32,
                    p.iter()
                        .map(|p| p[1])
                        .fold(f32::INFINITY, f32::min)
                        .floor()
                        .max(0.)
                        .min(size[1] as f32) as u32,
                ];
                let hi = [
                    p.iter()
                        .map(|p| p[0])
                        .fold(f32::NEG_INFINITY, f32::max)
                        .ceil()
                        .max(0.)
                        .min(size[0] as f32) as u32,
                    p.iter()
                        .map(|p| p[1])
                        .fold(f32::NEG_INFINITY, f32::max)
                        .ceil()
                        .max(0.)
                        .min(size[1] as f32) as u32,
                ];
                work = work.saturating_add(u64::from(hi[0] - lo[0]) * u64::from(hi[1] - lo[1]));
                ensure!(
                    work <= 128 * 1024 * 1024,
                    "snapshot triangle coverage budget"
                );
                let include = [
                    top_left(p[1], p[2]),
                    top_left(p[2], p[0]),
                    top_left(p[0], p[1]),
                ];
                for y in lo[1]..hi[1] {
                    check()?;
                    for x in lo[0]..hi[0] {
                        let point = [x as f32 + 0.5, y as f32 + 0.5];
                        let e = [
                            edge(p[1], p[2], point),
                            edge(p[2], p[0], point),
                            edge(p[0], p[1], point),
                        ];
                        if (0..3).any(|i| e[i] < 0. || (e[i] == 0. && !include[i])) {
                            continue;
                        }
                        let w = e.map(|e| e / area);
                        if let Some(grid)=&mosaic {
                            let index=(y*size[0]+x) as usize;
                            let coverage=mask.as_ref().map_or(1.,|(m,invert)|if *invert {1.-m[index]} else {m[index]});
                            let opacity:f32=(0..3).map(|i|part.colors[ids[i]][3]*w[i]).sum();
                            let [r,g,b]=grid.get(x,y).map(|c|c*opacity*coverage);
                            blend(&mut target[index],[r,g,b,coverage],PartBlend::Normal,true);
                            continue;
                        }
                        let uv = std::array::from_fn(|k| {
                            (0..3).map(|i| part.uvs[ids[i]][k] * w[i]).sum()
                        });
                        let color: [f32; 4] = std::array::from_fn(|k| {
                            (0..3).map(|i| part.colors[ids[i]][k] * w[i]).sum()
                        });
                        let sample = sample(texture, uv, &table);
                        let alpha = part.sample_alpha(sample[3] * color[3]);
                        let mut rgb: [f32; 3] = std::array::from_fn(|k| sample[k] * color[k]);
                        if !part.screen.is_empty() {
                            let screen: [f32; 3] = std::array::from_fn(|k| (0..3).map(|i| part.screen[ids[i]][k] * w[i]).sum());
                            // The 5.3 blend shader screens premultiplied colour unscaled by alpha.
                            let unscaled = if matches!(part.blend, PartBlend::Cubism { .. }) { sample[3].max(1e-5).recip() } else { 1. };
                            rgb = std::array::from_fn(|k| rgb[k] + screen[k] * unscaled - rgb[k] * screen[k]);
                        }
                        let alpha = match &mask {
                            Some((m, invert)) => {
                                let c = m[(y * size[0] + x) as usize];
                                alpha * if *invert { 1. - c } else { c }
                            }
                            None => alpha,
                        };
                        let mut src = [rgb[0] * alpha, rgb[1] * alpha, rgb[2] * alpha, alpha];
                        if let Some(grid) = &grid {
                            let Some(sampled) = grid.get(x, y) else { continue };
                            for k in 0..3 { src[k] = sampled[k] * alpha; }
                        }
                        blend(&mut target[(y * size[0] + x) as usize], src, part.blend, self.frame.stored_rgb);
                    }
                }
            }
        }
        let mut rgba = Vec::with_capacity(bytes);
        for (i, p) in target.iter().enumerate() {
            if i % 4096 == 0 {
                check()?;
            }
            if p[3] <= 1e-5 {
                rgba.extend_from_slice(&[0; 4]);
                continue;
            }
            let encode = |v: f32| {
                let straight = v / p[3];
                if self.frame.stored_rgb { (straight.clamp(0., 1.) * 255.).round() as u8 } else { transfer.encode(straight) }
            };
            rgba.extend_from_slice(&[
                encode(p[0]),
                encode(p[1]),
                encode(p[2]),
                (p[3] * 255.).round().clamp(0., 255.) as u8,
            ]);
        }
        Ok(ImageSurface {
            width: size[0],
            height: size[1],
            rgba,
        })
    }
}
impl MeshSnapshot {
    /// Per-pixel coverage of the union of clipping-mask parts.
    fn mask_coverage(
        &self,
        parts: &[usize],
        size: [u32; 2],
        scale: [f32; 2],
        table: &[f32; 256],
        work: &mut u64,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Vec<f32>> {
        let mut out = vec![0f32; (size[0] * size[1]) as usize];
        for &index in parts {
            let part = &self.frame.parts[index];
            let texture = &self.textures[part.texture as usize];
            for triangle in part.indices.chunks_exact(3) {
                let mut ids = [triangle[0] as usize, triangle[1] as usize, triangle[2] as usize];
                let mut p = ids.map(|i| [part.positions[i][0] * scale[0], part.positions[i][1] * scale[1]]);
                let mut area = edge(p[0], p[1], p[2]);
                ensure!(p.iter().flatten().all(|v| v.is_finite()) && area.is_finite(), "snapshot mask coordinate range");
                if area.abs() < 1e-8 {
                    continue;
                }
                if area < 0. {
                    ids.swap(1, 2);
                    p.swap(1, 2);
                    area = -area;
                }
                let bound = |axis: usize, f: fn(f32, f32) -> f32, init: f32, round: fn(f32) -> f32| {
                    round(p.iter().map(|p| p[axis]).fold(init, f)).max(0.).min(size[axis] as f32) as u32
                };
                let lo = [bound(0, f32::min, f32::INFINITY, f32::floor), bound(1, f32::min, f32::INFINITY, f32::floor)];
                let hi = [bound(0, f32::max, f32::NEG_INFINITY, f32::ceil), bound(1, f32::max, f32::NEG_INFINITY, f32::ceil)];
                *work = work.saturating_add(u64::from(hi[0] - lo[0]) * u64::from(hi[1] - lo[1]));
                ensure!(*work <= 128 * 1024 * 1024, "snapshot triangle coverage budget");
                let include = [top_left(p[1], p[2]), top_left(p[2], p[0]), top_left(p[0], p[1])];
                for y in lo[1]..hi[1] {
                    check()?;
                    for x in lo[0]..hi[0] {
                        let point = [x as f32 + 0.5, y as f32 + 0.5];
                        let e = [edge(p[1], p[2], point), edge(p[2], p[0], point), edge(p[0], p[1], point)];
                        if (0..3).any(|i| e[i] < 0. || (e[i] == 0. && !include[i])) {
                            continue;
                        }
                        let w = e.map(|e| e / area);
                        let uv = std::array::from_fn(|k| (0..3).map(|i| part.uvs[ids[i]][k] * w[i]).sum());
                        let opacity: f32 = (0..3).map(|i| part.colors[ids[i]][3] * w[i]).sum();
                        let alpha = part.sample_alpha(sample(texture, uv, table)[3] * opacity);
                        let c = if self.frame.coverage_masks { alpha } else if alpha > 0.5 { 1. } else { 0. };
                        let slot = &mut out[(y * size[0] + x) as usize];
                        *slot = slot.max(c);
                    }
                }
            }
        }
        Ok(out)
    }
}
fn edge(a: [f32; 2], b: [f32; 2], p: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
}
struct PixelGrid {
    region: crate::BackdropRegion,
    cell: u32,
    columns: u32,
    samples: Vec<[f32; 3]>,
}
impl PixelGrid {
    fn capture(
        target: &[[f32; 4]], stride: u32, region: crate::BackdropRegion,
        cell: u32, repeat: bool, check: &dyn Fn() -> Result<()>,
    ) -> Result<Self> {
        let [columns, rows] = region.extent.map(|length| length.div_ceil(cell));
        let grid = region.grid_coefficients(cell);
        let center = |axis: usize, index: u32| {
            let length = region.extent[axis];
            region.origin[axis] + if repeat {
                stored_grid_tap(index, length, grid[axis], grid[axis + 2])
            } else {
                (index * cell + cell / 2).min(length - 1)
            }
        };
        let mut samples = Vec::with_capacity(columns as usize * rows as usize);
        for row in 0..rows {
            check()?;
            let y = center(1, row);
            for column in 0..columns {
                let x = center(0, column);
                let [r, g, b, _] = target[(y * stride + x) as usize];
                samples.push([r, g, b]);
            }
        }
        Ok(Self { region, cell, columns, samples })
    }
    fn get(&self, x: u32, y: u32) -> Option<[f32; 3]> {
        let x = x.checked_sub(self.region.origin[0])?;
        let y = y.checked_sub(self.region.origin[1])?;
        (x < self.region.extent[0] && y < self.region.extent[1])
            .then(|| self.samples[((y / self.cell) * self.columns + x / self.cell) as usize])
    }
}

/// The reference point sampler truncates normalized UVs to 21 fractional
/// bits before multiplying by the clipped texture extent. Its shader uses
/// a reciprocal and a float MAD for the center of each cell.
fn stored_grid_tap(index: u32, extent: u32, step: f32, offset: f32) -> u32 {
    const FRACTION_BITS: u32 = 21;
    let uv = (index as f32).mul_add(step, offset);
    let fixed = (uv.fract() * (1u32 << FRACTION_BITS) as f32) as u64;
    ((fixed * u64::from(extent)) >> FRACTION_BITS) as u32
}

fn top_left(a: [f32; 2], b: [f32; 2]) -> bool {
    b[1] < a[1] || (b[1] == a[1] && b[0] > a[0])
}
fn sample(t: &SnapshotTexture, uv: [f32; 2], table: &[f32; 256]) -> [f32; 4] {
    let x = uv[0].clamp(0., 1.) * t.size[0] as f32 - 0.5;
    let y = uv[1].clamp(0., 1.) * t.size[1] as f32 - 0.5;
    sample_xy(t, x, y, table)
}
#[inline]
fn sample_xy(t: &SnapshotTexture, x: f32, y: f32, table: &[f32; 256]) -> [f32; 4] {
    let (ix, iy) = (x.floor() as i32, y.floor() as i32);
    let (fx, fy) = (x - x.floor(), y - y.floor());
    let get = |x: i32, y: i32| {
        let at = ((y.clamp(0, t.size[1] as i32 - 1) as u32 * t.size[0]
            + x.clamp(0, t.size[0] as i32 - 1) as u32)
            * 4) as usize;
        [
            table[t.rgba[at] as usize],
            table[t.rgba[at + 1] as usize],
            table[t.rgba[at + 2] as usize],
            t.rgba[at + 3] as f32 / 255.,
        ]
    };
    let a = get(ix, iy);
    if fx == 0. && fy == 0. {
        return a;
    }
    if fy == 0. {
        let b = get(ix + 1, iy);
        return std::array::from_fn(|k| a[k] * (1. - fx) + b[k] * fx);
    }
    if fx == 0. {
        let c = get(ix, iy + 1);
        return std::array::from_fn(|k| a[k] * (1. - fy) + c[k] * fy);
    }
    let (b, c, d) = (get(ix + 1, iy), get(ix, iy + 1), get(ix + 1, iy + 1));
    std::array::from_fn(|k| {
        (a[k] * (1. - fx) + b[k] * fx) * (1. - fy) + (c[k] * (1. - fx) + d[k] * fx) * fy
    })
}
#[inline]
fn blend(dst: &mut [f32; 4], src: [f32; 4], mode: PartBlend, stored_rgb: bool) {
    let a = src[3];
    if let PartBlend::Cubism { color, alpha } = mode {
        // The shader replaces the destination, also where the source is clear.
        let straight = if a > 0. { [src[0] / a, src[1] / a, src[2] / a] } else { [0.; 3] };
        *dst = crate::cubism_blend::composite(color, alpha, straight, a, *dst);
        return;
    }
    if a == 0. {
        return;
    }
    for i in 0..3 {
        dst[i] = match mode {
            // The stored-byte texture stage saturates straight RGB before
            // opacity. Its premultiplied upper bound is the source alpha.
            PartBlend::Normal if stored_rgb => src[i].clamp(0., a) + dst[i] * (1. - a),
            PartBlend::Normal | PartBlend::Pixelate { .. } => src[i] + dst[i] * (1. - a),
            PartBlend::Add => src[i] + dst[i],
            PartBlend::Subtract => dst[i] - src[i],
            PartBlend::Multiply => src[i] * dst[i] + dst[i] * (1. - a),
            PartBlend::Screen => src[i] * (1. - dst[i]) + dst[i],
            // Both inputs are premultiplied. Interpolate toward the minimum
            // straight colour at the existing destination coverage.
            PartBlend::Darken => dst[i] - (a * dst[i] - dst[3] * src[i]).max(0.),
            PartBlend::Overlay | PartBlend::HardLight => {
                let source = src[i] / a;
                let dest = dst[i];
                let selector = if mode == PartBlend::Overlay { dest } else { source };
                let effected = if selector >= 0.5 {
                    1. - 2. * (1. - source) * (1. - dest)
                } else {
                    2. * source * dest
                };
                dest + a * (effected - dest)
            }
            PartBlend::ColorDodge => {
                let source = src[i] / a;
                // Stored-channel dodge samples the preceding UNORM8 canvas.
                let dest = if stored_rgb {
                    (dst[i].clamp(0., 1.) * 255.).round_ties_even() / 255.
                } else {
                    dst[i]
                };
                let dodged = (dest / (1. - source).max(1e-21)).min(1.);
                dest + a * (dodged - dest)
            }
            PartBlend::Cubism { .. } => unreachable!(),
        };
    }
    if mode == PartBlend::Normal {
        dst[3] = a + dst[3] * (1. - a);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FramePart;
    #[test]
    fn stored_grid_centers_follow_normalized_sampling_of_the_clipped_texture() {
        for (index, cell, extent, texel) in [
            (8, 25, 300, 213), (6, 25, 250, 162), (3, 25, 175, 87),
            (7, 25, 180, 7), (2, 3, 7, 0), (8, 20, 180, 170),
        ] {
            let region = crate::BackdropRegion { origin: [0; 2], extent: [extent; 2] };
            let grid = region.grid_coefficients(cell);
            assert_eq!(stored_grid_tap(index, extent, grid[0], grid[2]), texel);
        }
    }
    #[test]
    fn color_dodge_reads_stored_destination_and_keeps_alpha() {
        let mut dst = [0.4, 0.4, 0.4, 0.5];
        blend(&mut dst, [0., 0.1, 0.4, 0.5], PartBlend::ColorDodge, true);
        for (channel, expected) in dst.into_iter().zip([0.4, 0.45, 0.7, 0.5]) {
            assert!((channel - expected).abs() < 1e-6);
        }
        let mut clear = [0.; 4];
        blend(&mut clear, [1.; 4], PartBlend::ColorDodge, true);
        assert_eq!(clear, [0.; 4]);
        let mut linear = [0.25 / 255., 0.75 / 255., 0., 1.];
        let mut stored = linear;
        blend(&mut linear, [1.; 4], PartBlend::ColorDodge, false);
        blend(&mut stored, [1.; 4], PartBlend::ColorDodge, true);
        assert_eq!(linear, [1., 1., 0., 1.]);
        assert_eq!(stored, [0., 1., 0., 1.]);
    }
    #[test]
    fn overlay_and_hard_light_choose_the_branch_per_channel_before_alpha() {
        let src = [0.4, 0.1, 0.25, 0.5];
        for (mode, expected) in [
            (PartBlend::Overlay, [0.26, 0.74, 0.5]),
            (PartBlend::HardLight, [0.44, 0.56, 0.5]),
        ] {
            let mut dst = [0.2, 0.8, 0.5, 0.9];
            blend(&mut dst, src, mode, false);
            assert_eq!(dst[3], 0.9);
            for (v,e) in dst.into_iter().zip(expected) { assert!((v-e).abs() < 1e-6); }
        }
    }

    fn quad(color: [f32; 4]) -> FramePart {
        FramePart {
            id: "quad".into(),
            texture: 0,
            positions: vec![[0., 0.], [4., 0.], [0., 4.], [4., 4.]],
            uvs: vec![[0., 0.], [1., 0.], [0., 1.], [1., 1.]],
            indices: vec![0, 1, 2, 2, 1, 3],
            colors: vec![color; 4],
            blend: PartBlend::Normal,
            masks: vec![],
            screen: Vec::new(),
            alpha_transfer: None,
            invert_mask: false,
            visible: true,
        }
    }
    fn snapshot(parts: Vec<FramePart>) -> MeshSnapshot {
        MeshSnapshot::new(
            PuppetFrame {
                layers: Vec::new(),
                stored_rgb: false,
                coverage_masks: false,
                size: [4., 4.],
                parts,
                textures: vec!["white".into()],
            },
            vec![SnapshotTexture {
                size: [1, 1],
                rgba: Arc::from([255u8; 4]),
            }],
        )
        .unwrap()
    }
    #[test]
    fn mosaic_reads_previous_draws_with_rectangular_cells_and_inverted_masks() {
        let mut mask=quad([1.;4]);
        mask.visible=false;
        for p in &mut mask.positions { p[0]*=0.5; }
        let mut effect=quad([0.,0.,0.,1.]);
        effect.masks=vec![0];
        effect.invert_mask=true;
        let mut source=snapshot(vec![mask,effect]);
        Arc::make_mut(&mut source.frame).stored_rgb=true;
        let source=source.with_mosaic(Arc::new(["quad".to_owned()].into()),[2.,1.]).unwrap();
        let backdrop:Vec<u8>=(0..16u8).flat_map(|i|[i*10,0,0,255]).collect();
        let output=source.render_over([4,4],&backdrop,&||Ok(())).unwrap();
        for (y,row) in output.rgba.chunks_exact(16).enumerate() {
            assert_eq!(&row[..8],&[0;8]);
            let red=40*y as u8+25;
            assert_eq!(&row[8..],&[red,0,0,255,red,0,0,255]);
        }
        assert!(source.render_over([4,4],&[],&||Ok(())).is_err());
    }
    #[test]
    fn screen_colours_follow_the_multiply_on_the_triangle_path() {
        let mut part = quad([0.5, 0., 1., 1.]);
        part.screen = vec![[0.5, 0.5, 0.]; 4];
        let result = snapshot(vec![part]).render([4, 4], &|| Ok(())).unwrap();
        let encode = |v: f32| crysirror_image::color::srgb8_transfer().encode(v);
        let expected = [encode(0.75), encode(0.5), encode(1.), 255];
        assert!(result.rgba.chunks_exact(4).all(|p| p == expected), "{:?}", &result.rgba[..4]);
    }
    #[test]
    fn adjacent_triangles_have_no_double_blended_seam_and_inputs_are_immutable() {
        let mut s = snapshot(vec![quad([1., 0., 0., 0.5])]);
        let out = s.capture([4, 4]).unwrap();
        assert!(out.rgba.chunks_exact(4).all(|p| p == [255, 0, 0, 128]));
        assert!(Arc::ptr_eq(&out, &s.capture([4, 4]).unwrap()));
        let a = Arc::new(s);
        let b = a.clone();
        let job = std::thread::spawn(move || b.render([2, 2], &|| Ok(())).unwrap());
        assert_eq!(job.join().unwrap().rgba, [255, 0, 0, 128].repeat(4));
    }
    #[test]
    fn linear_source_over_blends_and_reverse_winding_match() {
        let mut front = quad([1., 0., 0., 0.5]);
        front.indices = vec![2, 1, 0, 3, 1, 2];
        let result = snapshot(vec![quad([0., 1., 0., 1.]), front])
            .render([4, 4], &|| Ok(()))
            .unwrap();
        assert!(result.rgba.chunks_exact(4).all(|p| p == [188, 188, 0, 255]));
    }
    #[test]
    fn clipping_masks_limit_coverage() {
        // A hidden mask covering the left half clips the drawn quad.
        let mut mask = quad([1.; 4]);
        mask.visible = false;
        for p in &mut mask.positions {
            p[0] = p[0].min(2.);
        }
        let mut drawn = quad([1., 0., 0., 1.]);
        drawn.masks = vec![0];
        let image = snapshot(vec![mask.clone(), drawn.clone()]).render([4, 4], &|| Ok(())).unwrap();
        let alpha: Vec<u8> = image.rgba.chunks_exact(4).map(|p| p[3]).collect();
        assert_eq!(&alpha[..4], [255, 255, 0, 0]);
        drawn.invert_mask = true;
        let image = snapshot(vec![mask, drawn]).render([4, 4], &|| Ok(())).unwrap();
        let alpha: Vec<u8> = image.rgba.chunks_exact(4).map(|p| p[3]).collect();
        assert_eq!(&alpha[..4], [0, 0, 255, 255]);
    }
    #[test]
    fn mixed_inside_and_outside_mask_scopes_intersect() {
        let mut inside=quad([1.;4]);
        inside.visible=false;
        for v in &mut inside.positions {v[0]=v[0].min(2.);}
        let mut outside=quad([1.;4]);
        outside.visible=false;
        for v in &mut outside.positions {v[1]=v[1].min(2.);}
        let original=snapshot(vec![inside,outside,quad([1.;4])]);
        let frame=(*original.frame).clone().with_mask_stacks(vec![
            vec![],vec![],vec![(false,vec![0]),(true,vec![1])]
        ]).unwrap();
        let snap=MeshSnapshot::new(frame,original.textures.to_vec()).unwrap();
        let image=snap.render([4,4],&||Ok(())).unwrap();
        let alpha:Vec<_>=image.rgba.chunks_exact(4).map(|p|p[3]).collect();
        assert_eq!(alpha,[0,0,0,0,0,0,0,0,255,255,0,0,255,255,0,0]);
    }
    #[test]
    fn malformed_masks_limits_and_cancellation_are_explicit() {
        let mut q = quad([1.; 4]);
        q.invert_mask = true;
        assert!(
            MeshSnapshot::new(
                PuppetFrame {
                    layers: Vec::new(),
                    stored_rgb: false,
                    coverage_masks: false,
                    size: [4., 4.],
                    parts: vec![q],
                    textures: vec!["x".into()]
                },
                vec![SnapshotTexture {
                    size: [1, 1],
                    rgba: Arc::from([255u8; 4])
                }]
            )
            .is_err()
        );
        let s = snapshot(vec![quad([1.; 4])]);
        assert!(s.render([0, 4], &|| Ok(())).is_err());
        assert!(s.render([4, 4], &|| anyhow::bail!("cancelled")).is_err());
    }

    #[test]
    fn rectangular_capture_matches_triangle_reference_for_clipping_filtering_and_blends() {
        let pixels: Vec<_> = (0..35u16)
            .flat_map(|i| {
                [
                    (i * 7) as u8,
                    (255 - i * 5) as u8,
                    (i * 3) as u8,
                    (40 + i * 6) as u8,
                ]
            })
            .collect();
        for blend_mode in [
            PartBlend::Normal,
            PartBlend::Add,
            PartBlend::Subtract,
            PartBlend::Multiply,
            PartBlend::Screen,
            PartBlend::Darken,
            PartBlend::ColorDodge,
            PartBlend::Overlay,
            PartBlend::HardLight,
        ] {
            for rect in [
                [-1.25, -0.5, 6.5, 5.75],
                [0.5, 0.5, 3.5, 3.5],
                [0., 0., 4., 4.],
            ] {
                for uv in [[-0.2, -0.1, 1.2, 1.1], [1., 1., 0., 0.], [0., 0., 1., 1.]] {
                    let mut q = quad([0.8, 0.65, 0.9, 0.6]);
                    q.texture = 1;
                    q.positions = vec![
                        [rect[0], rect[1]],
                        [rect[2], rect[1]],
                        [rect[0], rect[3]],
                        [rect[2], rect[3]],
                    ];
                    q.uvs = vec![
                        [uv[0], uv[1]],
                        [uv[2], uv[1]],
                        [uv[0], uv[3]],
                        [uv[2], uv[3]],
                    ];
                    q.blend = blend_mode;
                    let s = MeshSnapshot::new(
                        PuppetFrame {
                            layers: Vec::new(),
                            stored_rgb: false,
                            coverage_masks: false,
                            size: [4., 4.],
                            textures: vec!["white".into(), "pattern".into()],
                            parts: vec![quad([0.2, 0.4, 0.6, 0.75]), q],
                        },
                        vec![
                            SnapshotTexture {
                                size: [1, 1],
                                rgba: Arc::from([255u8; 4]),
                            },
                            SnapshotTexture {
                                size: [7, 5],
                                rgba: pixels.clone().into(),
                            },
                        ],
                    )
                    .unwrap();
                    let fast = s.render_inner([9, 7], &|| Ok(()), true).unwrap();
                    let reference = s.render_inner([9, 7], &|| Ok(()), false).unwrap();
                    assert!(
                        fast.rgba
                            .iter()
                            .zip(&reference.rgba)
                            .all(|(a, b)| a.abs_diff(*b) <= 1),
                        "{blend_mode:?} {rect:?} {uv:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn rectangle_topology_guard_preserves_nonrectangular_and_gradient_draws() {
        for scenario in 0..4 {
            let mut q = quad([0.7, 0.4, 0.2, 0.65]);
            match scenario {
                0 => {
                    q.positions[2][0] = 1.;
                }
                1 => {
                    q.colors[1][0] = 0.9;
                }
                2 => {
                    q.uvs[3][0] = 0.7;
                }
                _ => {
                    q.indices = vec![0, 1, 2, 0, 1, 2];
                }
            }
            let s = snapshot(vec![q]);
            assert_eq!(
                s.render_inner([8, 8], &|| Ok(()), true).unwrap().rgba,
                s.render_inner([8, 8], &|| Ok(()), false).unwrap().rgba
            );
        }
    }

    #[test]
    fn large_feedback_quad_has_reference_pixels() {
        let size = [1024u32, 640];
        let pixels: Vec<_> = (0..size[0] * size[1])
            .flat_map(|i| {
                [
                    (i % 251) as u8,
                    ((i / size[0]) % 253) as u8,
                    (i % 193) as u8,
                    255,
                ]
            })
            .collect();
        let mut back = quad([1.; 4]);
        back.positions = vec![[0., 0.], [1024., 0.], [0., 640.], [1024., 640.]];
        let mut feedback = back.clone();
        feedback.colors = vec![[1., 1., 1., 200. / 255.]; 4];
        let snapshot = MeshSnapshot::new(
            PuppetFrame {
                layers: Vec::new(),
                stored_rgb: false,
                coverage_masks: false,
                size: [1024., 640.],
                parts: vec![back, feedback],
                textures: vec!["feedback".into()],
            },
            vec![SnapshotTexture {
                size,
                rgba: pixels.into(),
            }],
        )
        .unwrap();
        let clock = std::time::Instant::now();
        let fast = snapshot.render_inner(size, &|| Ok(()), true).unwrap();
        let fast_us = clock.elapsed().as_micros();
        let clock = std::time::Instant::now();
        let reference = snapshot.render_inner(size, &|| Ok(()), false).unwrap();
        eprintln!(
            "feedback capture fast_us={fast_us} triangle_us={}",
            clock.elapsed().as_micros()
        );
        assert!(
            fast.rgba
                .iter()
                .zip(&reference.rgba)
                .all(|(a, b)| a.abs_diff(*b) <= 1)
        );
    }
}
