// SPDX-License-Identifier: MPL-2.0
//! Canvas-space queries over evaluated E-mote geometry.
use super::*;

pub fn point_bounds(points: impl IntoIterator<Item = [f32; 2]>) -> Option<[f32; 4]> {
    let mut points = points.into_iter();
    let [x, y] = points.next()?;
    Some(points.fold([x, y, x, y], |[l, t, r, b], [x, y]| {
        [l.min(x), t.min(y), r.max(x), b.max(y)]
    }))
}

pub fn point_in_quad(q: [[f32; 2]; 4], p: [f32; 2]) -> bool {
    let mut inside = false;
    let [x, y] = p;
    for i in 0..4 {
        let [a, b] = q[i];
        let [c, d] = q[(i + 1) % 4];
        if (b > y) != (d > y) && x < (c - a) * (y - b) / (d - b) + a {
            inside = !inside;
        }
    }
    inside
}

/// Returns bounds, hit and processed vertex count. Use the same deformed
/// grid as the renderer, including the transform of each nested motion.
pub fn measure_pose(
    scene: &EmoteStaticScene,
    affine: [f32; 6],
    label: &str,
    point: Option<[f32; 2]>,
    opacity: f32,
    threshold: f32,
) -> Result<([f32; 4], bool, usize)> {
    let [a, b, c, d, x, y] = affine;
    let mut bounds: Option<[f32; 4]> = None;
    let mut hit = false;
    let mut vertices = 0;
    for sprite in scene.sprites.iter().filter(|s| {
        s.visible
            && !s.feedback_history
            && s.blend_mode & 15 != 6
            && !matches!(
                s.draw_frame_info.pass,
                EmoteDrawPass::MaskGeneration | EmoteDrawPass::StencilCompositeMask
            )
            && (label.is_empty() || s.label.as_deref() == Some(label))
    }) {
        let (w, h) = sprite.mesh.map_or((1, 1), |m| {
            (m.division_x.max(1) as usize, m.division_y.max(1) as usize)
        });
        ensure!(
            (w + 1)
                .checked_mul(h + 1)
                .is_some_and(|n| n <= MAX_VERTICES - vertices),
            "motion query mesh limit"
        );
        vertices += (w + 1) * (h + 1);
        let mut part = super::super::sprite_part(sprite, 0)?;
        if let Some(rect) = sprite.draw_frame_info.clip_rect {
            crysirror_puppet::clip_part_rect(&mut part, rect)?;
        }
        for pt in &mut part.positions {
            let [u, v] = *pt;
            *pt = [a * u + c * v + x, b * u + d * v + y];
        }
        if let Some(rect) = point_bounds(part.positions.iter().copied()) {
            bounds = Some(match bounds {
                None => rect,
                Some([l, t, r, b]) => [
                    rect[0].min(l),
                    rect[1].min(t),
                    rect[2].max(r),
                    rect[3].max(b),
                ],
            })
        }
        if let Some(p) = point
            && opacity * sprite.opacity > threshold
        {
            hit |= part.indices.chunks_exact(3).any(|tri| {
                let [i, j, k] = [0, 1, 2].map(|n| part.positions[tri[n] as usize]);
                point_in_quad([i, j, k, i], p)
            });
        }
    }
    Ok((bounds.unwrap_or_default(), hit, vertices))
}
