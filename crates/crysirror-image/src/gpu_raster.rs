// SPDX-License-Identifier: MPL-2.0
//! A device-free rasterizer with the pipeline state of the kzgpu device
//! (wamsoft/kzgpu 39db5ab761d5eb3f9b2f553f3bc3bd674caf396c,
//! `include/kzgpu/GpuDevice.h`): clip-space vertices, a viewport anchored at
//! the top-left, scissor rectangles, back-face culling, an 8-bit stencil
//! plane with equal tests or replace writes, separate colour and alpha
//! blend equations and RGBA8 targets.
//!
//! [`programs`] evaluates the built-in Canvas programs (`default`, `fill`,
//! the two transitions and the two clip programs of `shaders/builtin.json`)
//! per fragment, so a host without a GPU produces the pixels the original
//! device does. Triangles cover pixel centres with the top-left fill rule;
//! lines step their major axis through pixel centres and points cover the
//! pixel that contains them (`gl_PointSize` 1).
use crate::{
    ImageSurface,
    mip_sampler::{Filter, Sampler as MipSampler, Wrap as MipWrap},
};
use anyhow::{Result, bail, ensure};
pub use crysirror_core::service::{
    Blend, BlendFactor as Factor, BlendOp, PipelineState as State, Primitive, SamplerDesc, Stencil, Wrap,
};

pub mod device;

/// The Canvas `blendMode` table (`tTJSNI_GpuCanvas::MakeBlendState`):
/// 0 bmDisable (no blending), 1 bmOpaque, 2 bmAlpha, 3 bmAdd,
/// 4 bmAddWithAlpha, 5 bmSubtract, 6 bmMultiply, 7 bmMin, 8 bmMax,
/// 9 bmScreen; any other value blends like bmAlpha.
pub fn canvas_blend(mode: i64) -> Option<Blend> {
    use {BlendOp::*, Factor::*};
    let b = |color, alpha| Some(Blend { color, alpha });
    match mode {
        0 => None,
        1 => b((Add, One, Zero), (Add, One, Zero)),
        3 => b((Add, SrcAlpha, One), (Add, Zero, One)),
        4 => b((Add, SrcAlpha, One), (Add, SrcAlpha, One)),
        5 => b((ReverseSubtract, SrcAlpha, One), (Add, Zero, One)),
        6 => b((Add, DstColor, OneMinusSrcAlpha), (Add, Zero, One)),
        7 => b((Min, One, One), (Min, One, One)),
        8 => b((Max, One, One), (Max, One, One)),
        9 => b((Add, OneMinusDstColor, One), (Add, Zero, One)),
        _ => b((Add, SrcAlpha, OneMinusSrcAlpha), (Add, One, OneMinusSrcAlpha)),
    }
}

/// A colour target with its optional stencil plane.
pub struct Target<'a> {
    pub width: u32,
    pub height: u32,
    pub rgba: &'a mut [u8],
    pub stencil: Option<&'a mut [u8]>,
}

/// One interpolated vec4 per vertex; the fragment stage also receives its
/// screen-space derivatives.
pub type Varying = [f32; 4];
pub type Shade<'a> = dyn Fn(&Varying, &Varying, &Varying) -> Option<[f32; 4]> + 'a;

fn factor(f: Factor, s: [f32; 4], d: [f32; 4], c: usize) -> f32 {
    match f {
        Factor::Zero => 0.,
        Factor::One => 1.,
        Factor::SrcColor => s[c],
        Factor::OneMinusSrcColor => 1. - s[c],
        Factor::DstColor => d[c],
        Factor::OneMinusDstColor => 1. - d[c],
        Factor::SrcAlpha => s[3],
        Factor::OneMinusSrcAlpha => 1. - s[3],
        Factor::DstAlpha => d[3],
        Factor::OneMinusDstAlpha => 1. - d[3],
    }
}
/// One fragment through the fixed-function blend unit into RGBA8.
pub fn blend_pixel(out: &mut [u8], src: [f32; 4], blend: Option<Blend>) {
    let s = src.map(|v| if v.is_nan() { 0. } else { v.clamp(0., 1.) });
    let d: [f32; 4] = std::array::from_fn(|i| f32::from(out[i]) / 255.);
    for c in 0..4 {
        let v = match blend {
            None => s[c],
            Some(b) => {
                let (op, sf, df) = if c == 3 { b.alpha } else { b.color };
                let (a, e) = (s[c] * factor(sf, s, d, c), d[c] * factor(df, s, d, c));
                match op {
                    BlendOp::Add => a + e,
                    BlendOp::Subtract => a - e,
                    BlendOp::ReverseSubtract => e - a,
                    BlendOp::Min => s[c].min(d[c]),
                    BlendOp::Max => s[c].max(d[c]),
                }
            }
        };
        out[c] = (v.clamp(0., 1.) * 255. + 0.5) as u8;
    }
}

struct Raster<'a, 'b> {
    t: &'a mut Target<'b>,
    st: &'a State,
    shade: &'a Shade<'a>,
    rect: [i32; 4],
    budget: u64,
}
impl Raster<'_, '_> {
    fn fragment(&mut self, x: i32, y: i32, v: &Varying, dx: &Varying, dy: &Varying) {
        let i = y as usize * self.t.width as usize + x as usize;
        if let Stencil::Equal(r) = self.st.stencil {
            match self.t.stencil.as_deref() {
                Some(s) if s[i] == r => {}
                _ => return,
            }
        }
        let Some(color) = (self.shade)(v, dx, dy) else { return };
        if let Stencil::Replace(r) = self.st.stencil
            && let Some(s) = self.t.stencil.as_deref_mut()
        {
            s[i] = r;
        }
        if self.st.color_write {
            blend_pixel(&mut self.t.rgba[i * 4..i * 4 + 4], color, self.st.blend);
        }
    }
    fn spend(&mut self, n: u64) -> Result<()> {
        self.budget = self.budget.checked_sub(n).ok_or_else(|| anyhow::anyhow!("raster pixel limit"))?;
        Ok(())
    }
    fn triangle(&mut self, p: [[f32; 3]; 3], var: [&Varying; 3]) -> Result<()> {
        // p: window x, y and 1/w.
        let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
        if area == 0. || !area.is_finite() {
            return Ok(());
        }
        // Window y grows downwards, so a positive window area is clockwise
        // in device coordinates.
        if self.st.cull_back && area > 0. {
            return Ok(());
        }
        let [cl, ct, cr, cb] = self.rect;
        let x0 = (p.iter().map(|q| q[0]).fold(f32::MAX, f32::min).floor() as i32).max(cl);
        let x1 = (p.iter().map(|q| q[0]).fold(f32::MIN, f32::max).ceil() as i32).min(cr);
        let y0 = (p.iter().map(|q| q[1]).fold(f32::MAX, f32::min).floor() as i32).max(ct);
        let y1 = (p.iter().map(|q| q[1]).fold(f32::MIN, f32::max).ceil() as i32).min(cb);
        if x1 <= x0 || y1 <= y0 {
            return Ok(());
        }
        self.spend((x1 - x0) as u64 * (y1 - y0) as u64)?;
        let edge = |a: [f32; 3], b: [f32; 3], x: f32, y: f32| (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
        let sign = area.signum();
        let top_left = |a: [f32; 3], b: [f32; 3]| {
            let (dx, dy) = ((b[0] - a[0]) * sign, (b[1] - a[1]) * sign);
            (dy == 0. && dx < 0.) || dy > 0.
        };
        let tl = [top_left(p[1], p[2]), top_left(p[2], p[0]), top_left(p[0], p[1])];
        // Perspective-correct attributes: interpolate v/w and 1/w.
        let interp = |b: [f32; 3]| -> Varying {
            let iw = b[0] * p[0][2] + b[1] * p[1][2] + b[2] * p[2][2];
            std::array::from_fn(|k| (b[0] * var[0][k] * p[0][2] + b[1] * var[1][k] * p[1][2] + b[2] * var[2][k] * p[2][2]) / iw)
        };
        let bary = |x: f32, y: f32| {
            let w0 = edge(p[1], p[2], x, y) * sign;
            let w1 = edge(p[2], p[0], x, y) * sign;
            let w2 = edge(p[0], p[1], x, y) * sign;
            let s = area.abs();
            [w0 / s, w1 / s, w2 / s]
        };
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let w = [edge(p[1], p[2], px, py) * sign, edge(p[2], p[0], px, py) * sign, edge(p[0], p[1], px, py) * sign];
                if (0..3).any(|k| w[k] < 0. || (w[k] == 0. && !tl[k])) {
                    continue;
                }
                let b = bary(px, py);
                let v = interp(b);
                let vx = interp(bary(px + 1., py));
                let vy = interp(bary(px, py + 1.));
                let dx: Varying = std::array::from_fn(|k| vx[k] - v[k]);
                let dy: Varying = std::array::from_fn(|k| vy[k] - v[k]);
                self.fragment(x, y, &v, &dx, &dy);
            }
        }
        Ok(())
    }
    fn inside(&self, x: i32, y: i32) -> bool {
        let [cl, ct, cr, cb] = self.rect;
        x >= cl && x < cr && y >= ct && y < cb
    }
    fn line(&mut self, a: [f32; 3], b: [f32; 3], va: &Varying, vb: &Varying) -> Result<()> {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let steps = dx.abs().max(dy.abs());
        if !steps.is_finite() || steps < 1e-6 {
            return Ok(());
        }
        let n = steps.ceil() as u64;
        self.spend(n)?;
        let zero = [0.; 4];
        let x_major = dx.abs() >= dy.abs();
        let (start, end) = if x_major { (a[0], b[0]) } else { (a[1], b[1]) };
        let (lo, hi) = (start.min(end), start.max(end));
        let mut c = (lo - 0.5).ceil() + 0.5;
        while c < hi {
            let t = (c - start) / (end - start);
            let (x, y) = if x_major { (c, a[1] + dy * t) } else { (a[0] + dx * t, c) };
            let (ix, iy) = (x.floor() as i32, y.floor() as i32);
            if self.inside(ix, iy) {
                let v: Varying = std::array::from_fn(|k| va[k] + (vb[k] - va[k]) * t);
                self.fragment(ix, iy, &v, &zero, &zero);
            }
            c += 1.;
        }
        Ok(())
    }
}

/// Draws `indices` (or the vertices in order) as `primitive` into `target`.
/// `positions` are clip-space coordinates.
pub fn draw(
    target: &mut Target,
    state: &State,
    primitive: Primitive,
    positions: &[[f32; 4]],
    varyings: &[Varying],
    indices: Option<&[u32]>,
    shade: &Shade,
    check: &dyn Fn() -> Result<()>,
) -> Result<()> {
    let (w, h) = (target.width, target.height);
    ensure!(target.rgba.len() == crate::rgba_len(w, h)?, "raster target size");
    if let Some(s) = &target.stencil {
        ensure!(s.len() == w as usize * h as usize, "raster stencil size");
    }
    ensure!(varyings.len() == positions.len(), "raster varyings");
    ensure!(positions.len() <= 1 << 22 && indices.map_or(0, <[u32]>::len) <= 1 << 24, "raster vertex budget");
    if state.stencil != Stencil::Off && target.stencil.is_none() {
        bail!("stencil state without a stencil plane");
    }
    let [vw, vh] = state.viewport;
    let mut rect = [0, 0, w.min(vw.max(1)) as i32, h.min(vh.max(1)) as i32];
    if let Some([x, y, sw, sh]) = state.scissor {
        rect = [rect[0].max(x), rect[1].max(y), rect[2].min(x.saturating_add(sw)), rect[3].min(y.saturating_add(sh))];
    }
    if rect[2] <= rect[0] || rect[3] <= rect[1] {
        return Ok(());
    }
    let order: Vec<u32> = match indices {
        Some(i) => i.to_vec(),
        None => (0..positions.len() as u32).collect(),
    };
    for &i in &order {
        ensure!((i as usize) < positions.len(), "raster index outside the vertices");
    }
    let window = |i: u32| -> Option<[f32; 3]> {
        let [x, y, _, cw] = positions[i as usize];
        if !(cw > 0.) || !x.is_finite() || !y.is_finite() {
            return None;
        }
        Some([(x / cw + 1.) * 0.5 * vw as f32, (1. - y / cw) * 0.5 * vh as f32, 1. / cw])
    };
    let mut r = Raster { t: target, st: state, shade, rect, budget: 256 << 20 };
    let tri = |r: &mut Raster, q: [u32; 3]| -> Result<()> {
        let (Some(a), Some(b), Some(c)) = (window(q[0]), window(q[1]), window(q[2])) else { return Ok(()) };
        r.triangle([a, b, c], q.map(|i| &varyings[i as usize]))
    };
    let seg = |r: &mut Raster, a: u32, b: u32| -> Result<()> {
        let (Some(p), Some(q)) = (window(a), window(b)) else { return Ok(()) };
        r.line(p, q, &varyings[a as usize], &varyings[b as usize])
    };
    match primitive {
        Primitive::Triangles => {
            for q in order.chunks_exact(3) {
                check()?;
                tri(&mut r, [q[0], q[1], q[2]])?;
            }
        }
        Primitive::TriangleStrip => {
            for (k, q) in order.windows(3).enumerate() {
                check()?;
                tri(&mut r, if k % 2 == 0 { [q[0], q[1], q[2]] } else { [q[1], q[0], q[2]] })?;
            }
        }
        Primitive::Lines => {
            for q in order.chunks_exact(2) {
                seg(&mut r, q[0], q[1])?;
            }
        }
        Primitive::LineStrip => {
            for q in order.windows(2) {
                seg(&mut r, q[0], q[1])?;
            }
        }
        Primitive::Points => {
            r.spend(order.len() as u64)?;
            let zero = [0.; 4];
            for &i in &order {
                let Some(p) = window(i) else { continue };
                let (x, y) = (p[0].floor() as i32, p[1].floor() as i32);
                if r.inside(x, y) {
                    r.fragment(x, y, &varyings[i as usize], &zero, &zero);
                }
            }
        }
    }
    Ok(())
}

/// A bound texture: its mip levels (row 0 at V = 0) and sampler.
pub struct Bound<'a> {
    pub levels: &'a [ImageSurface],
    pub sampler: SamplerDesc,
}
impl Bound<'_> {
    /// `texture2D` with the derivatives of `uv`.
    pub fn sample(&self, uv: [f32; 2], dx: [f32; 2], dy: [f32; 2]) -> [f32; 4] {
        let Ok(mut s) = MipSampler::new(self.levels) else { return [0.; 4] };
        s.wrap = self.sampler.wrap.map(|w| match w {
            Wrap::Clamp => MipWrap::Clamp,
            Wrap::Repeat => MipWrap::Repeat,
            Wrap::Mirror => MipWrap::Mirror,
        });
        s.bottom_up = true;
        s.filter = match (self.sampler.linear, self.levels.len() > 1) {
            (false, _) => Filter::Point,
            (true, false) => Filter::Bilinear,
            (true, true) => Filter::Trilinear,
        };
        s.sample(uv, dx, dy)
    }
}

/// The built-in programs as fragment stages over `v_texCoord` (xy of the
/// varying) or `v_color` (the whole varying).
pub mod programs {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Program {
        /// `default`: `s_tex0` with alpha times `a_opacity`.
        Default { opacity: f32 },
        /// `fill`: the interpolated colour.
        Fill,
        /// `transition_crossfade` with `a_phase` and `a_opacity`.
        Crossfade { phase: f32, opacity: f32 },
        /// `transition_universal`: `s_tex2` alpha is the rule.
        Universal { phase: f32, vague: f32, opacity: f32 },
        /// `clip_stencil`: discard where `s_tex0` alpha is below the threshold.
        ClipStencil { threshold: f32 },
        /// `clip_mask`: `s_tex1` alpha over `a_maskRect` scales `s_tex0`.
        ClipMask { res: [f32; 2], mask_rect: [f32; 4], mask_uv: [f32; 2], use_mask: bool, opacity: f32 },
    }
    impl Program {
        /// The number of samplers the program reads.
        pub fn textures(&self) -> usize {
            match self {
                Self::Fill => 0,
                Self::Default { .. } | Self::ClipStencil { .. } => 1,
                Self::Crossfade { .. } | Self::ClipMask { .. } => 2,
                Self::Universal { .. } => 3,
            }
        }
    }
    fn mix_alpha(s1: [f32; 4], s2: [f32; 4], opa: f32, opacity: f32) -> [f32; 4] {
        let (a1, a2) = (s1[3], s2[3]);
        let a = a1 * (1. - opa);
        let mut alpha = 1.;
        if a != 0. {
            let b = a2 * opa;
            alpha = b / a;
            alpha = (alpha / (1. - b + alpha)).clamp(0., 1.);
        }
        let ar = a1 + (a2 - a1) * opa;
        let m = |i: usize| s1[i] + (s2[i] - s1[i]) * alpha;
        [m(0), m(1), m(2), ar * opacity]
    }
    /// Shades one fragment. Missing textures read opaque white like the
    /// device's placeholder binding.
    pub fn shade(p: &Program, tex: &[Option<Bound>], v: &Varying, dx: &Varying, dy: &Varying) -> Option<[f32; 4]> {
        let uv = [v[0], v[1]];
        let (gx, gy) = ([dx[0], dx[1]], [dy[0], dy[1]]);
        let at = |i: usize, uv: [f32; 2], gx: [f32; 2], gy: [f32; 2]| match tex.get(i) {
            Some(Some(t)) => t.sample(uv, gx, gy),
            _ => [1.; 4],
        };
        Some(match *p {
            Program::Default { opacity } => {
                let mut c = at(0, uv, gx, gy);
                c[3] *= opacity;
                c
            }
            Program::Fill => *v,
            Program::Crossfade { phase, opacity } => {
                mix_alpha(at(0, uv, gx, gy), at(1, uv, gx, gy), phase.clamp(0., 1.), opacity)
            }
            Program::Universal { phase, vague, opacity } => {
                let rule = at(2, uv, gx, gy)[3];
                let vague = vague.max(1. / 255.);
                let thres = phase.clamp(0., 1.) * (1. + vague);
                let opa = ((thres - rule) / vague).clamp(0., 1.);
                mix_alpha(at(0, uv, gx, gy), at(1, uv, gx, gy), opa, opacity)
            }
            Program::ClipStencil { threshold } => {
                if at(0, uv, gx, gy)[3] < threshold {
                    return None;
                }
                [0.; 4]
            }
            Program::ClipMask { res, mask_rect, mask_uv, use_mask, opacity } => {
                let mut c = at(0, uv, gx, gy);
                if use_mask {
                    let m = [(uv[0] * res[0] - mask_rect[0]) / mask_rect[2], (uv[1] * res[1] - mask_rect[1]) / mask_rect[3]];
                    let mut a = 0.;
                    if (0. ..=1.).contains(&m[0]) && (0. ..=1.).contains(&m[1]) {
                        a = at(1, [m[0] * mask_uv[0], m[1] * mask_uv[1]], [0.; 2], [0.; 2])[3];
                    }
                    c[3] *= a;
                }
                c[3] *= opacity;
                c
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{programs::*, *};

    fn quad(x0: f32, y0: f32, x1: f32, y1: f32, size: [f32; 2]) -> Vec<[f32; 4]> {
        // default.vert: ortho * vec4(a_pos, 0, 1).
        [[x0, y0], [x0, y1], [x1, y0], [x1, y1]]
            .map(|[x, y]| [x * 2. / size[0] - 1., 1. - y * 2. / size[1], 0., 1.])
            .to_vec()
    }
    fn state(blend: Option<Blend>) -> State {
        State { blend, color_write: true, stencil: Stencil::Off, cull_back: false, scissor: None, viewport: [4, 4] }
    }

    #[test]
    fn fill_quad_covers_the_rectangle_and_blends_alpha() {
        let mut px = vec![0u8; 4 * 4 * 4];
        let mut t = Target { width: 4, height: 4, rgba: &mut px, stencil: None };
        let pos = quad(1., 1., 3., 3., [4., 4.]);
        let col = vec![[1., 0., 0., 0.5]; 4];
        draw(&mut t, &state(canvas_blend(2)), Primitive::TriangleStrip, &pos, &col, None,
            &|v, dx, dy| shade(&Program::Fill, &[], v, dx, dy), &|| Ok(())).unwrap();
        assert_eq!(&px[0..4], &[0; 4]);
        let i = (1 * 4 + 1) * 4;
        // src*a + dst*(1-a) and a + dst_a*(1-a).
        assert_eq!(&px[i..i + 4], &[128, 0, 0, 128]);
        let i = (3 * 4 + 3) * 4;
        assert_eq!(&px[i..i + 4], &[0; 4]);
    }

    #[test]
    fn stencil_replace_then_equal_limits_the_second_draw() {
        let mut px = vec![0u8; 64];
        let mut st = vec![0u8; 16];
        let mut t = Target { width: 4, height: 4, rgba: &mut px, stencil: Some(&mut st) };
        let mut s = state(None);
        s.stencil = Stencil::Replace(1);
        s.color_write = false;
        let col = vec![[1.; 4]; 4];
        draw(&mut t, &s, Primitive::TriangleStrip, &quad(0., 0., 2., 4., [4., 4.]), &col, None,
            &|v, dx, dy| shade(&Program::Fill, &[], v, dx, dy), &|| Ok(())).unwrap();
        s.stencil = Stencil::Equal(1);
        s.color_write = true;
        draw(&mut t, &s, Primitive::TriangleStrip, &quad(0., 0., 4., 4., [4., 4.]), &col, None,
            &|v, dx, dy| shade(&Program::Fill, &[], v, dx, dy), &|| Ok(())).unwrap();
        assert_eq!(px[0..4], [255; 4]);
        assert_eq!(px[3 * 4..3 * 4 + 4], [0; 4]);
    }

    #[test]
    fn crossfade_matches_the_shader_and_culling_drops_clockwise_faces() {
        let a = ImageSurface { width: 1, height: 1, rgba: vec![255, 0, 0, 255] };
        let b = ImageSurface { width: 1, height: 1, rgba: vec![0, 0, 255, 255] };
        let tex = [
            Some(Bound { levels: std::slice::from_ref(&a), sampler: SamplerDesc::default() }),
            Some(Bound { levels: std::slice::from_ref(&b), sampler: SamplerDesc::default() }),
        ];
        let c = shade(&Program::Crossfade { phase: 0.25, opacity: 1. }, &tex, &[0.5; 4], &[0.; 4], &[0.; 4]).unwrap();
        // alpha = (b / a) / (1 - b + b / a) with a = 0.75, b = 0.25.
        let k = (1. / 3.) / (1. - 0.25 + 1. / 3.);
        assert!((c[0] - (1. - k)).abs() < 1e-5 && (c[2] - k).abs() < 1e-5 && c[3] == 1.);
        let mut px = vec![0u8; 64];
        let mut t = Target { width: 4, height: 4, rgba: &mut px, stencil: None };
        let mut s = state(None);
        s.cull_back = true;
        // (0,0),(0,4),(4,0): counter-clockwise in device coordinates.
        let front = quad(0., 0., 4., 4., [4., 4.]);
        let col = vec![[1.; 4]; 4];
        let fill = |v: &Varying, dx: &Varying, dy: &Varying| shade(&Program::Fill, &[], v, dx, dy);
        draw(&mut t, &s, Primitive::Triangles, &front[..3], &col[..3], None, &fill, &|| Ok(())).unwrap();
        assert_eq!(px[0], 255);
        px.fill(0);
        let mut t = Target { width: 4, height: 4, rgba: &mut px, stencil: None };
        draw(&mut t, &s, Primitive::Triangles, &front[..3], &col[..3], Some(&[0, 2, 1]), &fill, &|| Ok(())).unwrap();
        assert_eq!(px[0], 0);
    }

    #[test]
    fn lines_and_points_hit_pixel_centres() {
        let mut px = vec![0u8; 64];
        let mut t = Target { width: 4, height: 4, rgba: &mut px, stencil: None };
        let ndc = |x: f32, y: f32| [x * 0.5 - 1., 1. - y * 0.5, 0., 1.];
        let pos = [ndc(0., 1.5), ndc(4., 1.5), ndc(3.5, 3.5)];
        let col = vec![[1.; 4]; 3];
        let fill = |v: &Varying, dx: &Varying, dy: &Varying| shade(&Program::Fill, &[], v, dx, dy);
        draw(&mut t, &state(None), Primitive::Lines, &pos[..2], &col[..2], None, &fill, &|| Ok(())).unwrap();
        draw(&mut t, &state(None), Primitive::Points, &pos[2..], &col[2..], None, &fill, &|| Ok(())).unwrap();
        for x in 0..4 {
            assert_eq!(px[(4 + x) * 4], 255, "line pixel {x}");
        }
        assert_eq!(px[(3 * 4 + 3) * 4], 255);
        assert_eq!(px[0], 0);
    }
}
