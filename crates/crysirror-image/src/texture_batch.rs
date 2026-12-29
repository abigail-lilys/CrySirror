// SPDX-License-Identifier: MPL-2.0
//! CPU texture batches for offscreen targets, with separate RGB and alpha factors.
pub mod gl_effect;
mod groups;
use crate::{
    mip_sampler::bilinear_at,
    vector_geometry::{Affine2, invert_affine, transform_point, transform_rect, validate_affine},
};
use anyhow::{Context, Result, ensure};
pub use groups::{Command, Mask, Paint, render_commands};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub enum Blend {
    Replace,
    Alpha,
    Add,
    AddAlpha,
    Subtract,
    Multiply,
    Min,
    Max,
    Screen,
}
pub struct Draw {
    pub size: [u32; 2],
    pub source: Arc<[u8]>,
    pub matrix: Affine2,
    pub opacity: u8,
    pub blend: Blend,
    /// Destination left, top, width and height.
    pub clip: Option<[i32; 4]>,
}
/// One fragment through the adaptor's blend state, in 0..=255 units.
fn apply(out: &mut [u8], s: [f32; 4], mode: Blend) {
    let a = s[3] / 255.;
    for i in 0..4 {
        let v = s[i];
        let d = f32::from(out[i]);
        let n = match mode {
            Blend::Replace => v,
            Blend::Min => v.min(d),
            Blend::Max => v.max(d),
            Blend::AddAlpha => d + v * a,
            Blend::Alpha if i == 3 => v + d * (1. - a),
            Blend::Alpha => v * a + d * (1. - a),
            _ if i == 3 => d,
            Blend::Add => d + v * a,
            Blend::Subtract => d - v * a,
            Blend::Multiply => v * d / 255. + d * (1. - a),
            Blend::Screen => d + v * (1. - d / 255.),
        };
        out[i] = n.round() as u8;
    }
}
/// Commands must reference immutable, tightly packed, straight RGBA8 images.
pub fn render(
    [w, h]: [u32; 2],
    clear: [u8; 4],
    draws: &[Draw],
    straight_output: bool,
    check: &dyn Fn() -> Result<()>,
) -> Result<Vec<u8>> {
    check()?;
    let len = crate::rgba_len(w, h)?;
    ensure!(len <= 64 << 20 && draws.len() <= 1024, "texture batch size");
    let mut out = clear.repeat(len / 4);
    let mut remaining = 128u64 << 20;
    for draw in draws {
        render_one([w, h], &mut out, draw, None, &mut remaining, check)?;
    }
    if straight_output {
        straight_pixels(&mut out, w, check)?;
    }
    Ok(out)
}
fn render_one(
    [w, h]: [u32; 2],
    out: &mut [u8],
    draw: &Draw,
    stencil: Option<&[u8]>,
    remaining: &mut u64,
    check: &dyn Fn() -> Result<()>,
) -> Result<()> {
    check()?;
    let [sw, sh] = draw.size;
    ensure!(
        sw > 0 && sh > 0 && crate::rgba_len(sw, sh)? == draw.source.len(),
        "texture size"
    );
    validate_affine(draw.matrix)?;
    let inv = invert_affine(draw.matrix).context("texture inverse")?;
    let [x, y, bw, bh] = transform_rect(draw.matrix, [0., 0., sw as f32, sh as f32]);
    let [l, t, cw, ch] = draw.clip.unwrap_or([0, 0, w as i32, h as i32]);
    let x0 = (x.floor() as i32).max(l).max(0);
    let y0 = (y.floor() as i32).max(t).max(0);
    let x1 = ((x + bw).ceil() as i32)
        .min(l.saturating_add(cw))
        .min(w as i32);
    let y1 = ((y + bh).ceil() as i32)
        .min(t.saturating_add(ch))
        .min(h as i32);
    if x1 <= x0 || y1 <= y0 {
        return Ok(());
    }
    *remaining = remaining
        .checked_sub((x1 - x0) as u64 * (y1 - y0) as u64)
        .context("texture batch pixel limit")?;
    let texel = |x: i32, y: i32| {
        let x = x.clamp(0, sw as i32 - 1) as usize;
        let y = y.clamp(0, sh as i32 - 1) as usize;
        let at = (y * sw as usize + x) * 4;
        std::array::from_fn(|c| f32::from(draw.source[at + c]))
    };
    for y in y0..y1 {
        check()?;
        for x in x0..x1 {
            let i = y as usize * w as usize + x as usize;
            if stencil.is_some_and(|bits| bits.get(i) != Some(&1)) {
                continue;
            }
            let [u, v] = transform_point(inv, [x as f32 + 0.5, y as f32 + 0.5]);
            if !(0.0..sw as f32).contains(&u) || !(0.0..sh as f32).contains(&v) {
                continue;
            }
            let mut s = bilinear_at(u - 0.5, v - 0.5, texel);
            s[3] *= f32::from(draw.opacity) / 255.;
            let at = (y as usize * w as usize + x as usize) * 4;
            apply(&mut out[at..at + 4], s, draw.blend);
        }
    }
    Ok(())
}
fn straight_pixels(out: &mut [u8], w: u32, check: &dyn Fn() -> Result<()>) -> Result<()> {
    for row in out.chunks_exact_mut(w as usize * 4) {
        check()?;
        for pixel in row.chunks_exact_mut(4) {
            let a = u32::from(pixel[3]);
            if a > 0 && a < 255 {
                for c in &mut pixel[..3] {
                    *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clip_opacity_and_straight_output() -> Result<()> {
        let draws = [Draw {
            size: [1, 1],
            source: Arc::from([255, 0, 0, 255]),
            matrix: [2., 0., 0., 1., 0., 0.],
            opacity: 128,
            blend: Blend::Alpha,
            clip: Some([1, 0, 1, 1]),
        }];
        assert_eq!(
            render([2, 1], [0; 4], &draws, false, &|| Ok(()))?,
            [0, 0, 0, 0, 128, 0, 0, 128]
        );
        assert_eq!(
            render([2, 1], [0; 4], &draws, true, &|| Ok(()))?,
            [0, 0, 0, 0, 255, 0, 0, 128]
        );
        Ok(())
    }
}
