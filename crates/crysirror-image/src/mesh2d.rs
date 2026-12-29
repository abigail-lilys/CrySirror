// SPDX-License-Identifier: MPL-2.0
//! Textured 2D mesh batches with blend modes, colour filters and stencil
//! masks: the `kzgpu_mesh2d_batch` contract that Kirikiri Z's 2D mesh
//! plug-ins (motion, Live2D, LivLiv) draw through. Rust adaptation of
//! wamsoft/kzgpu 39db5ab761d5eb3f9b2f553f3bc3bd674caf396c,
//! `include/kzgpu/kzgpu_mesh2d.h` and `src/GpuMesh2D.cpp` (MIT, notice in
//! docs/third-party/kzgpu.txt); the constants keep the original values.
//!
//! [`draw`] is the device-free executor. It evaluates the built-in
//! `mesh2d` / `mesh2d_mask` programs
//! ([`crysirror_shaders::kzgpu`](../../crysirror_shaders/kzgpu/index.html))
//! per pixel centre with the renderer's blend state, scissor and stencil
//! operations into an RGBA8 target and its 8-bit stencil plane, so CPU
//! capture paths composite exactly like the GPU path.
use crate::{
    ImageSurface,
    mip_sampler::{Filter, Sampler, Wrap, reduce_rgba8},
};
use anyhow::{Result, bail, ensure};
use std::sync::Arc;

pub const ITEM_DRAW: u32 = 0;
pub const ITEM_CLEAR_STENCIL: u32 = 1;

pub const FLAG_CLIP: u32 = 0x1;
pub const FLAG_ALPHA_MULADD: u32 = 0x2;
pub const FLAG_TRIANGLE_STRIP: u32 = 0x4;

pub const BLEND_ALPHA: u32 = 0;
pub const BLEND_OPAQUE: u32 = 1;
pub const BLEND_ADD_ALPHA: u32 = 2;
pub const BLEND_ADD: u32 = 3;
pub const BLEND_SUBTRACT: u32 = 4;
pub const BLEND_MULTIPLY: u32 = 5;
pub const BLEND_SCREEN: u32 = 6;
pub const BLEND_EMBED: u32 = 7;
pub const BLEND_PREMULTIPLIED: u32 = 8;

pub const STENCIL_NONE: u32 = 0;
pub const STENCIL_WRITE: u32 = 1;
pub const STENCIL_INCREMENT: u32 = 2;
pub const STENCIL_DECREMENT: u32 = 3;
pub const STENCIL_TEST: u32 = 4;

pub const FILTER_NONE: u32 = 0;
pub const FILTER_BLEND: u32 = 1;
pub const FILTER_ADD: u32 = 2;
pub const FILTER_SUBTRACT: u32 = 3;
pub const FILTER_NEGATE: u32 = 4;
pub const FILTER_GRAYSCALE: u32 = 5;

pub const POST_NONE: u32 = 0;
pub const POST_INVERT: u32 = 1;
pub const POST_MUL_ALPHA: u32 = 2;
pub const POST_ALPHA_CUTOFF: u32 = 3;

pub const TEXTURE_MIPMAPS: u32 = 0x1;
pub const TEXTURE_RGBA: u32 = 0x2;

pub const PIXEL_BGRA: u32 = 0;
pub const PIXEL_RGBA: u32 = 1;

/// A mesh texture (`Mesh2DRenderer::CreateTexture`). Levels are stored
/// R, G, B, A with row 0 at the top; level 0 starts transparent black.
#[derive(Clone, Debug)]
pub struct Texture {
    levels: Arc<Vec<ImageSurface>>,
    mipmaps: bool,
}
impl Texture {
    pub fn new(width: u32, height: u32, flags: u32) -> Result<Self> {
        ensure!(width > 0 && height > 0 && width <= 16384 && height <= 16384, "mesh texture size");
        ensure!(flags & !(TEXTURE_MIPMAPS | TEXTURE_RGBA) == 0, "unknown mesh texture flags {flags:#x}");
        let base = ImageSurface { width, height, rgba: vec![0; crate::rgba_len(width, height)?] };
        let mipmaps = flags & TEXTURE_MIPMAPS != 0;
        let mut t = Self { levels: Arc::new(vec![base]), mipmaps };
        if mipmaps {
            t.rebuild_mips()?;
        }
        Ok(t)
    }
    pub fn width(&self) -> u32 {
        self.levels[0].width
    }
    pub fn height(&self) -> u32 {
        self.levels[0].height
    }
    pub fn levels(&self) -> &[ImageSurface] {
        &self.levels
    }
    fn rebuild_mips(&mut self) -> Result<()> {
        let levels = Arc::make_mut(&mut self.levels);
        levels.truncate(1);
        while let Some(last) = levels.last().filter(|l| l.width > 1 || l.height > 1) {
            let rgba = reduce_rgba8(last.width, last.height, &last.rgba)?;
            let (width, height) = ((last.width / 2).max(1), (last.height / 2).max(1));
            levels.push(ImageSurface { width, height, rgba });
        }
        Ok(())
    }
    /// `UpdateTexture`: rewrites a rectangle (row 0 at the top) and rebuilds
    /// the mip chain of a mipmapped texture.
    pub fn update(&mut self, x: u32, y: u32, w: u32, h: u32, pixels: &[u8], pitch: usize, format: u32) -> Result<()> {
        ensure!(w > 0 && h > 0, "empty mesh texture update");
        ensure!(
            u64::from(x) + u64::from(w) <= u64::from(self.width()) && u64::from(y) + u64::from(h) <= u64::from(self.height()),
            "mesh texture update outside the texture"
        );
        ensure!(format == PIXEL_BGRA || format == PIXEL_RGBA, "unknown mesh pixel format {format}");
        ensure!(pitch >= w as usize * 4 && pixels.len() >= pitch * (h as usize - 1) + w as usize * 4, "mesh texture pixels");
        let base = &mut Arc::make_mut(&mut self.levels)[0];
        let width = base.width as usize;
        for row in 0..h as usize {
            let src = &pixels[row * pitch..row * pitch + w as usize * 4];
            let at = ((y as usize + row) * width + x as usize) * 4;
            let dst = &mut base.rgba[at..at + w as usize * 4];
            if format == PIXEL_RGBA {
                dst.copy_from_slice(src);
            } else {
                for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                    d.copy_from_slice(&[s[2], s[1], s[0], s[3]]);
                }
            }
        }
        if self.mipmaps {
            self.rebuild_mips()?;
        }
        Ok(())
    }
}

/// `kzgpu_mesh2d_item`; `texture` indexes the textures passed to [`draw`]
/// (`None` samples white).
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub kind: u32,
    pub flags: u32,
    pub texture: Option<usize>,
    pub blend: u32,
    pub stencil: u32,
    pub stencil_ref: u32,
    pub first_index: u32,
    pub index_count: u32,
    pub base_vertex: i32,
    pub filter: u32,
    pub post: u32,
    pub color_scale: f32,
    pub filter_color: [f32; 4],
    pub screen_color: [f32; 3],
    pub alpha_mul: f32,
    pub alpha_add: f32,
    /// Left, top, right, bottom in mesh coordinates (with [`FLAG_CLIP`]).
    pub clip: [f32; 4],
}
impl Default for Item {
    fn default() -> Self {
        Self {
            kind: ITEM_DRAW,
            flags: 0,
            texture: None,
            blend: BLEND_ALPHA,
            stencil: STENCIL_NONE,
            stencil_ref: 0,
            first_index: 0,
            index_count: 0,
            base_vertex: 0,
            filter: FILTER_NONE,
            post: POST_NONE,
            color_scale: 1.,
            filter_color: [0.; 4],
            screen_color: [0.; 3],
            alpha_mul: 1.,
            alpha_add: 0.,
            clip: [0.; 4],
        }
    }
}

/// `kzgpu_mesh2d_batch`.
#[derive(Clone, Debug, PartialEq)]
pub struct Batch {
    /// `x' = m0*x + m2*y + m4`, `y' = m1*x + m3*y + m5`.
    pub matrix: [f32; 6],
    pub opacity: f32,
    /// Lowest alpha a mask shape keeps (0 means 64/255).
    pub mask_threshold: f32,
    pub positions: Vec<[f32; 2]>,
    /// Top-left origin.
    pub tex_coords: Vec<[f32; 2]>,
    /// R, G, B, A per vertex; empty means white.
    pub colors: Vec<[u8; 4]>,
    pub indices: Vec<u32>,
    pub items: Vec<Item>,
}

/// The current drawing target (`DrawTarget`).
pub struct Target<'a> {
    pub width: u32,
    pub height: u32,
    /// RGBA8 as stored by the blend unit.
    pub rgba: &'a mut [u8],
    /// The target's stencil plane, one byte per pixel. Batches that use the
    /// stencil skip their stencil items without it, as the original does.
    pub stencil: Option<&'a mut [u8]>,
    /// Host transform applied before the batch matrix (same layout).
    pub matrix: [f32; 6],
    /// Host scissor: left, top, width, height.
    pub clip: Option<[i32; 4]>,
    /// Host stencil clip: plain items draw only where this plane equals the
    /// reference.
    pub stencil_clip: Option<(&'a [u8], u8)>,
}

fn multiply(a: [f32; 6], b: [f32; 6]) -> [f32; 6] {
    [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
    ]
}

#[derive(Clone, Copy)]
enum Factor {
    Zero,
    One,
    OneMinusSrcColor,
    SrcAlpha,
    OneMinusSrcAlpha,
    DstColor,
    DstAlpha,
    OneMinusDstAlpha,
}
#[derive(Clone, Copy)]
enum Op {
    Add,
    ReverseSubtract,
}
/// `MakeMesh2DBlend`: (colour op, src, dst, alpha op, src, dst), or `None`
/// for blending disabled.
fn blend_state(mode: u32) -> Option<(Op, Factor, Factor, Op, Factor, Factor)> {
    use Factor::*;
    Some(match mode {
        BLEND_OPAQUE => return None,
        BLEND_ADD_ALPHA => (Op::Add, SrcAlpha, One, Op::Add, SrcAlpha, One),
        BLEND_ADD => (Op::Add, One, One, Op::Add, One, One),
        BLEND_SUBTRACT => (Op::ReverseSubtract, SrcAlpha, One, Op::Add, Zero, One),
        BLEND_MULTIPLY => (Op::Add, DstColor, OneMinusSrcAlpha, Op::Add, Zero, One),
        BLEND_SCREEN => (Op::Add, One, OneMinusSrcColor, Op::Add, One, OneMinusSrcAlpha),
        BLEND_EMBED => (Op::Add, OneMinusDstAlpha, DstAlpha, Op::Add, Zero, One),
        BLEND_PREMULTIPLIED => (Op::Add, One, OneMinusSrcAlpha, Op::Add, One, OneMinusSrcAlpha),
        _ => (Op::Add, SrcAlpha, OneMinusSrcAlpha, Op::Add, One, OneMinusSrcAlpha),
    })
}
fn factor(f: Factor, s: [f32; 4], d: [f32; 4], c: usize) -> f32 {
    match f {
        Factor::Zero => 0.,
        Factor::One => 1.,
        Factor::OneMinusSrcColor => 1. - s[c],
        Factor::SrcAlpha => s[3],
        Factor::OneMinusSrcAlpha => 1. - s[3],
        Factor::DstColor => d[c],
        Factor::DstAlpha => d[3],
        Factor::OneMinusDstAlpha => 1. - d[3],
    }
}
fn unorm(v: f32) -> u8 {
    (v.clamp(0., 1.) * 255. + 0.5) as u8
}
fn write(out: &mut [u8], s: [f32; 4], mode: u32) {
    let s = s.map(|v| v.clamp(0., 1.));
    let Some((cop, cs, cd, aop, as_, ad)) = blend_state(mode) else {
        for c in 0..4 {
            out[c] = unorm(s[c]);
        }
        return;
    };
    let d: [f32; 4] = std::array::from_fn(|c| f32::from(out[c]) / 255.);
    for c in 0..4 {
        let (op, sf, df) = if c == 3 { (aop, as_, ad) } else { (cop, cs, cd) };
        let (a, b) = (s[c] * factor(sf, s, d, c), d[c] * factor(df, s, d, c));
        out[c] = unorm(match op {
            Op::Add => a + b,
            Op::ReverseSubtract => b - a,
        });
    }
}

/// `mesh2d.frag` after the texture fetch.
fn shade(t: [f32; 4], v: [f32; 4], opacity: f32, it: &Item) -> Option<[f32; 4]> {
    let mut c = t;
    let fc = it.filter_color;
    if it.filter == FILTER_GRAYSCALE {
        let g = 0.298912 * c[0] + 0.586611 * c[1] + 0.114478 * c[2];
        for k in 0..3 {
            c[k] += (g - c[k]) * fc[3];
        }
    }
    for k in 0..4 {
        c[k] *= v[k];
    }
    for k in 0..3 {
        c[k] *= it.color_scale;
        c[k] = c[k] + it.screen_color[k] - c[k] * it.screen_color[k];
    }
    c[3] *= opacity;
    for k in 0..3 {
        match it.filter {
            FILTER_BLEND => c[k] += (fc[k] - c[k]) * fc[3],
            FILTER_ADD => c[k] += fc[k] * fc[3],
            FILTER_SUBTRACT => c[k] -= fc[k] * fc[3],
            FILTER_NEGATE => c[k] += (1. - c[k] - c[k]) * fc[3],
            _ => {}
        }
    }
    match it.post {
        POST_INVERT => (0..3).for_each(|k| c[k] = 1. - c[k]),
        POST_MUL_ALPHA => (0..3).for_each(|k| c[k] *= c[3]),
        POST_ALPHA_CUTOFF if c[3] < 0.0000001 => return None,
        _ => {}
    }
    Some(c)
}

fn mask_shape(it: &Item) -> bool {
    matches!(it.stencil, STENCIL_WRITE | STENCIL_INCREMENT | STENCIL_DECREMENT)
}

/// Draws `batch` into `target` (`Mesh2DRenderer::Draw`) and returns the
/// number of items drawn. Malformed batches fail.
pub fn draw(target: &mut Target, batch: &Batch, textures: &[&Texture], check: &dyn Fn() -> Result<()>) -> Result<u32> {
    let (w, h) = (target.width, target.height);
    ensure!(target.rgba.len() == crate::rgba_len(w, h)?, "mesh target size");
    if let Some(s) = &target.stencil {
        ensure!(s.len() == w as usize * h as usize, "mesh stencil size");
    }
    if let Some((s, _)) = target.stencil_clip {
        ensure!(s.len() == w as usize * h as usize, "mesh stencil clip size");
    }
    ensure!(!batch.items.is_empty(), "mesh batch has no items");
    let n = batch.positions.len();
    ensure!(batch.tex_coords.len() == n, "mesh batch texture coordinates");
    ensure!(batch.colors.is_empty() || batch.colors.len() == n, "mesh batch colours");
    ensure!(batch.items.len() <= 1 << 16 && batch.indices.len() <= 1 << 24 && n <= 1 << 22, "mesh batch budget");
    for it in &batch.items {
        ensure!(it.kind == ITEM_DRAW || it.kind == ITEM_CLEAR_STENCIL, "unknown mesh item type {}", it.kind);
        ensure!(it.stencil <= STENCIL_TEST, "unknown mesh stencil mode {}", it.stencil);
        ensure!(it.filter <= FILTER_GRAYSCALE && it.post <= POST_ALPHA_CUTOFF, "unknown mesh filter");
        ensure!(it.flags & !(FLAG_CLIP | FLAG_ALPHA_MULADD | FLAG_TRIANGLE_STRIP) == 0, "unknown mesh item flags");
        if let Some(t) = it.texture {
            ensure!(t < textures.len(), "mesh item texture {t} is not bound");
        }
    }
    let model = multiply(target.matrix, batch.matrix);
    let threshold = if batch.mask_threshold > 0. { batch.mask_threshold } else { 64. / 255. };
    let (mut cl, mut ct, mut cr, mut cb) = (0i32, 0i32, w as i32, h as i32);
    if let Some([x, y, cw, ch]) = target.clip {
        cl = cl.max(x);
        ct = ct.max(y);
        cr = cr.min(x.saturating_add(cw));
        cb = cb.min(y.saturating_add(ch));
    }
    let samplers: Vec<Sampler> = textures
        .iter()
        .map(|t| {
            let mut s = Sampler::new(t.levels())?;
            s.wrap = [Wrap::Clamp; 2];
            s.bottom_up = true;
            s.filter = if t.levels().len() > 1 { Filter::Trilinear } else { Filter::Bilinear };
            Ok(s)
        })
        .collect::<Result<_>>()?;
    let mut budget = 256u64 << 20;
    let mut drawn = 0;
    for it in &batch.items {
        check()?;
        if it.kind == ITEM_CLEAR_STENCIL {
            if let Some(s) = target.stencil.as_deref_mut() {
                s.fill(it.stencil_ref as u8);
            }
            continue;
        }
        if it.index_count == 0 {
            continue;
        }
        if u64::from(it.first_index) + u64::from(it.index_count) > batch.indices.len() as u64 {
            continue;
        }
        if it.stencil != STENCIL_NONE && target.stencil.is_none() {
            continue;
        }
        let (mut sl, mut st, mut sr, mut sb) = (cl, ct, cr, cb);
        if it.flags & FLAG_CLIP != 0 {
            let (mut l, mut t, mut r, mut bt) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for y in [it.clip[1], it.clip[3]] {
                for x in [it.clip[0], it.clip[2]] {
                    let px = model[0] * x + model[2] * y + model[4];
                    let py = model[1] * x + model[3] * y + model[5];
                    (l, t, r, bt) = (l.min(px), t.min(py), r.max(px), bt.max(py));
                }
            }
            sl = sl.max(l.floor() as i32);
            st = st.max(t.floor() as i32);
            sr = sr.min(r.ceil() as i32);
            sb = sb.min(bt.ceil() as i32);
        }
        if sr <= sl || sb <= st {
            continue;
        }
        let range = &batch.indices[it.first_index as usize..(it.first_index + it.index_count) as usize];
        let tris: Vec<[u32; 3]> = if it.flags & FLAG_TRIANGLE_STRIP != 0 {
            range.windows(3).enumerate().map(|(k, q)| if k % 2 == 0 { [q[0], q[1], q[2]] } else { [q[1], q[0], q[2]] }).collect()
        } else {
            range.chunks_exact(3).map(|q| [q[0], q[1], q[2]]).collect()
        };
        let sampler = it.texture.map(|t| &samplers[t]);
        let mask = mask_shape(it);
        let r8 = it.stencil_ref as u8;
        for tri in tris {
            let mut v = [0usize; 3];
            for k in 0..3 {
                let i = i64::from(tri[k]) + i64::from(it.base_vertex);
                if i < 0 || i as usize >= n {
                    bail!("mesh index outside the vertices");
                }
                v[k] = i as usize;
            }
            let p: [[f32; 2]; 3] = v.map(|i| {
                let [x, y] = batch.positions[i];
                [model[0] * x + model[2] * y + model[4], model[1] * x + model[3] * y + model[5]]
            });
            if p.iter().flatten().any(|c| !c.is_finite()) {
                continue;
            }
            let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
            if area == 0. {
                continue;
            }
            let x0 = (p.iter().map(|q| q[0]).fold(f32::MAX, f32::min).floor() as i32).max(sl);
            let x1 = (p.iter().map(|q| q[0]).fold(f32::MIN, f32::max).ceil() as i32).min(sr);
            let y0 = (p.iter().map(|q| q[1]).fold(f32::MAX, f32::min).floor() as i32).max(st);
            let y1 = (p.iter().map(|q| q[1]).fold(f32::MIN, f32::max).ceil() as i32).min(sb);
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            budget = budget.checked_sub((x1 - x0) as u64 * (y1 - y0) as u64).ok_or_else(|| anyhow::anyhow!("mesh batch pixel limit"))?;
            let uv = v.map(|i| batch.tex_coords[i]);
            let col = v.map(|i| batch.colors.get(i).copied().unwrap_or([255; 4]).map(|c| f32::from(c) / 255.));
            // Texture coordinate derivatives are constant over an affine triangle.
            let inv = 1. / area;
            let grad = |a: [f32; 3]| {
                let dx = ((a[1] - a[0]) * (p[2][1] - p[0][1]) - (a[2] - a[0]) * (p[1][1] - p[0][1])) * inv;
                let dy = ((a[2] - a[0]) * (p[1][0] - p[0][0]) - (a[1] - a[0]) * (p[2][0] - p[0][0])) * inv;
                [dx, dy]
            };
            let gu = grad([uv[0][0], uv[1][0], uv[2][0]]);
            let gv = grad([uv[0][1], uv[1][1], uv[2][1]]);
            // Edge functions with the top-left fill rule on both windings.
            // Use the same origin for both directions of a shared edge.
            // Reversing the edge then exchanges the two rounded products
            // exactly, so adjacent triangles cannot both exclude the sample.
            let edge = |a: [f32; 2], b: [f32; 2], x: f32, y: f32| {
                (a[0] - x) * (b[1] - y) - (a[1] - y) * (b[0] - x)
            };
            let sign = area.signum();
            let top_left = |a: [f32; 2], b: [f32; 2]| {
                let (dx, dy) = ((b[0] - a[0]) * sign, (b[1] - a[1]) * sign);
                (dy == 0. && dx < 0.) || dy > 0.
            };
            let tl = [top_left(p[1], p[2]), top_left(p[2], p[0]), top_left(p[0], p[1])];
            for y in y0..y1 {
                let py = y as f32 + 0.5;
                for x in x0..x1 {
                    let px = x as f32 + 0.5;
                    let e = [edge(p[1], p[2], px, py) * sign, edge(p[2], p[0], px, py) * sign, edge(p[0], p[1], px, py) * sign];
                    if (0..3).any(|k| e[k] < 0. || (e[k] == 0. && !tl[k])) {
                        continue;
                    }
                    let b = e.map(|q| q * inv * sign);
                    let at = y as usize * w as usize + x as usize;
                    let mix = |q: [f32; 3]| q[0] * b[0] + q[1] * b[1] + q[2] * b[2];
                    let tc = [mix([uv[0][0], uv[1][0], uv[2][0]]), mix([uv[0][1], uv[1][1], uv[2][1]])];
                    let vc: [f32; 4] = std::array::from_fn(|c| mix([col[0][c], col[1][c], col[2][c]]));
                    let tex = sampler.map_or([1.; 4], |s| s.sample(tc, [gu[0], gv[0]], [gu[1], gv[1]]));
                    if mask {
                        let stencil = target.stencil.as_deref_mut().unwrap();
                        let mut a = tex[3] * vc[3];
                        if it.flags & FLAG_ALPHA_MULADD != 0 {
                            a = (a * it.alpha_mul + it.alpha_add).clamp(0., 1.);
                        }
                        if a <= threshold {
                            continue;
                        }
                        let s = &mut stencil[at];
                        match it.stencil {
                            STENCIL_WRITE => *s = r8,
                            STENCIL_INCREMENT if *s == r8 => *s = s.saturating_add(1),
                            STENCIL_DECREMENT if *s == r8 => *s = s.saturating_sub(1),
                            _ => {}
                        }
                        continue;
                    }
                    if it.stencil == STENCIL_TEST {
                        if target.stencil.as_deref().unwrap()[at] != r8 {
                            continue;
                        }
                    } else if let Some((plane, r)) = target.stencil_clip
                        && plane[at] != r
                    {
                        continue;
                    }
                    let Some(c) = shade(tex, vc, batch.opacity, it) else { continue };
                    write(&mut target.rgba[at * 4..at * 4 + 4], c, it.blend);
                }
            }
        }
        drawn += 1;
    }
    Ok(drawn)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(x0: f32, y0: f32, x1: f32, y1: f32) -> (Vec<[f32; 2]>, Vec<[f32; 2]>, Vec<u32>) {
        (vec![[x0, y0], [x1, y0], [x0, y1], [x1, y1]], vec![[0., 0.], [1., 0.], [0., 1.], [1., 1.]], vec![0, 1, 2, 2, 1, 3])
    }
    fn batch(items: Vec<Item>, quads: &[[f32; 4]]) -> Batch {
        let mut b = Batch {
            matrix: [1., 0., 0., 1., 0., 0.],
            opacity: 1.,
            mask_threshold: 0.5,
            positions: vec![],
            tex_coords: vec![],
            colors: vec![],
            indices: vec![],
            items,
        };
        for q in quads {
            let (p, t, i) = quad(q[0], q[1], q[2], q[3]);
            let base = b.positions.len() as u32;
            b.positions.extend(p);
            b.tex_coords.extend(t);
            b.indices.extend(i.into_iter().map(|k| k + base));
        }
        b
    }

    #[test]
    fn premultiplied_quad_covers_pixel_centres() {
        let mut tex = Texture::new(1, 1, TEXTURE_RGBA).unwrap();
        tex.update(0, 0, 1, 1, &[128, 0, 0, 128], 4, PIXEL_RGBA).unwrap();
        let mut rgba = vec![0u8; 4 * 4 * 4];
        let b = batch(vec![Item { texture: Some(0), blend: BLEND_PREMULTIPLIED, index_count: 6, ..Item::default() }], &[[1., 1., 3., 3.]]);
        let mut t = Target { width: 4, height: 4, rgba: &mut rgba, stencil: None, matrix: [1., 0., 0., 1., 0., 0.], clip: None, stencil_clip: None };
        assert_eq!(draw(&mut t, &b, &[&tex], &|| Ok(())).unwrap(), 1);
        let px = |x: usize, y: usize| &rgba[(y * 4 + x) * 4..(y * 4 + x) * 4 + 4];
        assert_eq!(px(1, 1), [128, 0, 0, 128]);
        assert_eq!(px(2, 2), [128, 0, 0, 128]);
        assert_eq!(px(0, 0), [0; 4]);
        assert_eq!(px(3, 3), [0; 4]);
    }

    #[test]
    fn shared_fractional_edge_covers_sample_once() {
        let mut tex = Texture::new(1, 1, TEXTURE_RGBA).unwrap();
        tex.update(0, 0, 1, 1, &[128, 0, 0, 128], 4, PIXEL_RGBA).unwrap();
        let mut b = batch(vec![Item { texture: Some(0), blend: BLEND_PREMULTIPLIED, index_count: 6, ..Item::default() }], &[[0., 0., 9., 11.]]);
        b.positions = vec![[0.996557, 0.044556383], [8.860161, 10.04496], [0., 10.], [9., 0.]];
        for order in [[0, 1, 2, 1, 0, 3], [1, 0, 2, 0, 1, 3]] {
            b.indices = order.to_vec();
            let mut rgba = vec![0; 9 * 11 * 4];
            let mut target = Target { width: 9, height: 11, rgba: &mut rgba, stencil: None, matrix: [1., 0., 0., 1., 0., 0.], clip: None, stencil_clip: None };
            draw(&mut target, &b, &[&tex], &|| Ok(())).unwrap();
            assert_eq!(rgba[(4 * 9 + 4) * 4], 128);
        }
    }

    #[test]
    fn stencil_write_then_test_masks_the_second_draw() {
        let mut shape = Texture::new(2, 1, 0).unwrap();
        // Left texel opaque, right texel transparent (BGRA upload).
        shape.update(0, 0, 2, 1, &[0, 0, 0, 255, 0, 0, 0, 0], 8, PIXEL_BGRA).unwrap();
        let mut rgba = vec![0u8; 8 * 2 * 4];
        let mut stencil = vec![9u8; 16];
        let items = vec![
            Item { kind: ITEM_CLEAR_STENCIL, stencil_ref: 0, ..Item::default() },
            Item { texture: Some(0), stencil: STENCIL_WRITE, stencil_ref: 3, index_count: 6, ..Item::default() },
            Item { texture: None, stencil: STENCIL_TEST, stencil_ref: 3, blend: BLEND_PREMULTIPLIED, first_index: 6, index_count: 6, ..Item::default() },
        ];
        let b = batch(items, &[[0., 0., 8., 2.], [0., 0., 8., 2.]]);
        let mut t = Target { width: 8, height: 2, rgba: &mut rgba, stencil: Some(&mut stencil), matrix: [1., 0., 0., 1., 0., 0.], clip: None, stencil_clip: None };
        draw(&mut t, &b, &[&shape], &|| Ok(())).unwrap();
        // The bilinear edge crosses 0.5 at the middle of the target.
        assert_eq!(&stencil[..8], [3, 3, 3, 3, 0, 0, 0, 0]);
        assert_eq!(&rgba[..4], [255; 4]);
        assert_eq!(&rgba[7 * 4..8 * 4], [0; 4]);
    }

    #[test]
    fn multiply_filter_absorbs_destination_colour() {
        // LivLiv's multiply item: filter BLEND toward 1 - absorb, then MUL_ALPHA.
        let mut rgba = vec![200u8, 200, 200, 255];
        let item = Item {
            blend: BLEND_MULTIPLY,
            filter: FILTER_BLEND,
            post: POST_MUL_ALPHA,
            filter_color: [0.5, 1., 1., 1.],
            index_count: 6,
            ..Item::default()
        };
        let mut b = batch(vec![item], &[[0., 0., 1., 1.]]);
        b.colors = vec![[255, 255, 255, 128]; 4];
        let mut t = Target { width: 1, height: 1, rgba: &mut rgba, stencil: None, matrix: [1., 0., 0., 1., 0., 0.], clip: None, stencil_clip: None };
        draw(&mut t, &b, &[], &|| Ok(())).unwrap();
        // dst * (src·a) + dst * (1 - a) with src = 0.5 on red, a = 128/255.
        let a = 128. / 255.;
        let red = 200. / 255. * 0.5 * a + 200. / 255. * (1. - a);
        assert_eq!(rgba, [unorm(red), 200, 200, 255]);
    }

    #[test]
    fn unknown_values_fail_visibly() {
        let mut rgba = vec![0u8; 4];
        let b = batch(vec![Item { blend: BLEND_ALPHA, stencil: 9, index_count: 6, ..Item::default() }], &[[0., 0., 1., 1.]]);
        let mut t = Target { width: 1, height: 1, rgba: &mut rgba, stencil: None, matrix: [1., 0., 0., 1., 0., 0.], clip: None, stencil_clip: None };
        assert!(draw(&mut t, &b, &[], &|| Ok(())).is_err());
        assert!(Texture::new(1, 1, 0x80).is_err());
    }
}
