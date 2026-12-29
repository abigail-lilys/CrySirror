// SPDX-License-Identifier: MPL-2.0
//! Expand the silhouette in canvas pixels. Offscreen stencil layers move
//! with their consumers, since those layers are sampled in canvas space.
use super::*;
use crysirror_puppet::PartBlend;

pub(super) fn apply(frame: &mut PuppetFrame, radius: f32, rgb: [u8; 3]) -> Result<()> {
    if frame.parts.is_empty() || radius <= 0. {
        return Ok(());
    }
    ensure!(radius.is_finite() && radius <= 16., "motion outline radius");
    let mut offsets = Vec::new();
    for ring in 1..=radius.ceil() as usize {
        let r = radius.min(ring as f32);
        let count = 8 * ring;
        for i in 0..count {
            let (s, c) = (std::f32::consts::TAU * i as f32 / count as f32).sin_cos();
            offsets.push([r * c, r * s]);
        }
    }
    let copies = offsets.len() + 1;
    fn counts(frame: &PuppetFrame) -> [usize; 3] {
        let mut n = [frame.parts.len(), 0, 0];
        for p in &frame.parts {
            n[1] += p.positions.len();
            n[2] += p.indices.len();
        }
        for layer in &frame.layers {
            for (a, b) in n.iter_mut().zip(counts(layer)) {
                *a += b;
            }
        }
        n
    }
    let [parts, vertices, indices] = counts(frame);
    ensure!(
        frame.parts.len() * copies <= MAX_PARTS
            && parts * copies <= MAX_PARTS * 4
            && vertices * copies <= MAX_VERTICES
            && indices * copies <= MAX_VERTICES * 6,
        "motion outline geometry budget"
    );
    let textures = frame.textures.len();
    let base = std::mem::take(&mut frame.parts);
    let layers = std::mem::take(&mut frame.layers);
    for [dx, dy] in offsets.into_iter().chain([[0., 0.]]) {
        let at = frame.parts.len();
        let layer_offset = frame.layers.len();
        for layer in &layers {
            frame.layers.push(
                layer
                    .clone()
                    .into_canvas(frame.size, [1., 0., 0., 1., dx, dy])?,
            );
        }
        for part in &base {
            let mut p = part.clone();
            for index in &mut p.masks {
                *index += at
            }
            if p.texture as usize >= textures {
                p.texture += layer_offset as u32
            }
            if dx != 0. || dy != 0. {
                for [x, y] in &mut p.positions {
                    *x += dx;
                    *y += dy;
                }
                if p.visible {
                    for v in &mut p.colors {
                        v[..3].fill(0.)
                    }
                    p.screen.clear();
                    if rgb != [0; 3] {
                        p.screen
                            .resize(p.positions.len(), rgb.map(|v| f32::from(v) / 255.));
                    }
                    p.blend = PartBlend::Normal;
                }
            }
            frame.parts.push(p);
        }
    }
    frame.validate()
}
