// SPDX-License-Identifier: MPL-2.0
//! Continuous translation of a non-rotating ellipsoid against static geometry.
//! Scale into unit-sphere space before choosing the earliest triangle hit.
use crate::sweep_ball_triangle;
use anyhow::{Result, ensure};
use glam::Vec3;

/// Return the corrected world-space center and whether motion was blocked.
/// Tangential displacement is retained when the ellipsoid reaches a wall.
/// The skin distance is measured in units of the corresponding radius.
pub fn slide_ellipsoid(
    faces: &[[[f32; 3]; 3]],
    start: [f32; 3],
    displacement: [f32; 3],
    radii: [f32; 3],
    skin: f32,
) -> Result<([f32; 3], bool)> {
    let r = Vec3::from(radii);
    ensure!(
        r.is_finite() && r.min_element() > 1e-6 && skin.is_finite() && skin >= 0.,
        "invalid ellipsoid"
    );
    let skin = skin.clamp(1e-5, 0.1);
    let mut center = Vec3::from(start) / r;
    let mut motion = Vec3::from(displacement) / r;
    ensure!(center.is_finite() && motion.is_finite(), "invalid movement");
    let mut blocked = false;
    for _ in 0..5 {
        let len = motion.length();
        if len < 1e-7 {
            break;
        }
        let lo = center.min(center + motion) - Vec3::ONE;
        let hi = center.max(center + motion) + Vec3::ONE;
        let mut first = 1.;
        let mut contact = None;
        for face in faces {
            let [a, b, c] = face.map(|v| Vec3::from(v) / r);
            ensure!(
                a.is_finite() && b.is_finite() && c.is_finite(),
                "invalid collision triangle"
            );
            if a.min(b).min(c).cmpgt(hi).any()
                || a.max(b).max(c).cmplt(lo).any()
                || (b - a).cross(c - a).length_squared() <= 1e-16
            {
                continue;
            }
            if let Some((fraction, n)) = sweep_ball_triangle(center, motion, 1., [a, b, c], first)?
                && fraction >= 0.
                && fraction <= first
                && n.dot(motion) < -1e-6 * len
            {
                first = fraction;
                contact = Some(n);
            }
        }
        let Some(n) = contact else {
            center += motion;
            break;
        };
        blocked = true;
        let t = (first - skin / len).max(0.);
        center += motion * t;
        motion *= 1. - t;
        motion -= n * motion.dot(n);
    }
    Ok(((center * r).to_array(), blocked))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ellipsoid_floor_slide_and_departure() {
        let ground = [
            [[-20., 0., -20.], [20., 0., -20.], [20., 0., 20.]],
            [[-20., 0., -20.], [20., 0., 20.], [-20., 0., 20.]],
        ];
        let radius = [1., 2., 0.5];
        let (p, hit) =
            slide_ellipsoid(&ground, [0., 9., 0.], [5., -20., 0.], radius, 0.001).unwrap();
        assert!(
            hit && (p[0] - 5.).abs() < 0.02 && (p[1] - 2.).abs() < 0.02,
            "{p:?}"
        );
        let (q, hit) = slide_ellipsoid(&ground, [0., 2., 0.], [0., 1., 0.], radius, 0.001).unwrap();
        assert!(!hit && q == [0., 3., 0.]);
        assert!(slide_ellipsoid(&ground, p, q, [1., 0., 1.], 0.).is_err());
    }
}
