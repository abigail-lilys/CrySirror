// SPDX-License-Identifier: MPL-2.0
//! Hull ordering is observable from geometry.vertices. Linux 6000.7
//! 15d69b0 starts at the point farthest from the bounds midpoint,
//! swap-removes it and the farthest remaining endpoint, then takes
//! the right chain of each directed edge (15d74f0).
use super::*;

const TOLERANCE: f32 = 0.01; // twice the default linear slop
fn take_farthest(points: &mut Vec<Vec2>, from: Vec2) -> Vec2 {
    let mut index = 0;
    for i in 1..points.len() {
        if points[i].distance_squared(from) > points[index].distance_squared(from) {
            index = i;
        }
    }
    points.swap_remove(index)
}
fn right(a: Vec2, b: Vec2, p: Vec2) -> f32 {
    (p - a).perp_dot((b - a).normalize_or_zero())
}
fn chain(a: Vec2, b: Vec2, input: &[Vec2], out: &mut Vec<Vec2>) {
    let mut best = 0.;
    let mut index = 0;
    let mut side = [Vec2::ZERO; N];
    let mut count = 0;
    for &p in input {
        let d = right(a, b, p);
        if d > 0. {
            if d > best {
                index = count;
                best = d;
            }
            side[count] = p;
            count += 1;
        }
    }
    if best < TOLERANCE {
        return;
    }
    let far = side[index];
    // Eliminate the pivot explicitly, including at extreme coordinate scales.
    side.copy_within(index + 1..count, index);
    let rest = &side[..count - 1];
    chain(a, far, rest, out);
    out.push(far);
    chain(far, b, rest, out);
}

impl Polygon {
    pub(super) fn hull(points: &[Vec2], radius: f32) -> Self {
        if !(3..=N).contains(&points.len()) || !radius.is_finite() || radius < 0. {
            return Self::default();
        }
        let mut unique = Vec::with_capacity(points.len());
        let mut min = points[0];
        let mut max = min;
        for (i, &p) in points.iter().enumerate() {
            if !p.is_finite() {
                return Self::default();
            }
            min = min.min(p);
            max = max.max(p);
            // The native weld test compares against the original prefix.
            if !points[..i]
                .iter()
                .any(|q| p.distance_squared(*q) < 0.0025_f32.powi(2))
            {
                unique.push(p);
            }
        }
        if unique.len() < 3 {
            return Self::default();
        }
        let a = take_farthest(&mut unique, (min + max) * 0.5);
        let b = take_farthest(&mut unique, a);
        let mut hull = Vec::with_capacity(points.len());
        hull.push(a);
        let side = |a, b| {
            let mut buf = Vec::with_capacity(unique.len());
            buf.extend(
                unique
                    .iter()
                    .copied()
                    .filter(|&p| right(a, b, p) >= TOLERANCE),
            );
            buf
        };
        chain(a, b, &side(a, b), &mut hull);
        hull.push(b);
        chain(b, a, &side(b, a), &mut hull);
        if hull.len() > N {
            return Self::default();
        }
        // Merge consecutive collinear edges, restarting at zero after removal.
        while hull.len() >= 3 {
            let n = hull.len();
            let Some(i) =
                (0..n).find(|&i| right(hull[i], hull[(i + 2) % n], hull[(i + 1) % n]) <= TOLERANCE)
            else {
                break;
            };
            hull.remove((i + 1) % n);
        }
        if hull.len() < 3 {
            return Self::default();
        }
        let count = hull.len();
        let mut result = Self {
            count,
            radius,
            ..Default::default()
        };
        result.v[..count].copy_from_slice(&hull);
        for i in 0..count {
            let edge = hull[(i + 1) % count] - hull[i];
            result.n[i] = Vec2::new(edge.y, -edge.x).normalize_or_zero();
        }
        // The centroid is for the unrounded hull, even for rounded polygons.
        let mut area = 0.;
        let mut moment = Vec2::ZERO;
        for pair in hull[1..].windows(2) {
            let a = pair[0] - hull[0];
            let b = pair[1] - hull[0];
            let weight = a.perp_dot(b) * 0.5;
            moment += weight / 3. * (a + b);
            area += weight;
        }
        if area <= 0. || !area.is_finite() {
            return Self::default();
        }
        result.c = hull[0] + moment / area;
        result
    }

    pub(super) fn valid(&self) -> bool {
        (3..=N).contains(&self.count)
            && self.c.is_finite()
            && self.n[..self.count].iter().all(|n| n.is_finite())
            && Self::hull(&self.v[..self.count], self.radius).count == self.count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hull_rejects_thin_triangles_and_reduces_interior_points() {
        let a = Vec2::ZERO;
        let b = Vec2::X;
        let c = Vec2::Y;
        assert_eq!(Polygon::hull(&[a, b, Vec2::new(0.3, 0.0099)], 0.).count, 0);
        assert_eq!(Polygon::hull(&[a, b, c, Vec2::NAN], 0.).count, 0);
        let hull = Polygon::hull(&[a, c, b, Vec2::splat(0.2), Vec2::splat(0.0001), a], 0.4);
        assert!(hull.valid());
        assert_eq!(hull.count, 3);
        assert!(hull.c.abs_diff_eq(Vec2::splat(1. / 3.), 1e-5));
        for (i, (u, v)) in hull.edges().enumerate() {
            assert!((v - u).perp_dot(hull.c - u) > 0.);
            assert!(hull.n[i].dot(hull.c - u) < 0.);
        }
        let square = Polygon::hull(&[a, c, b, Vec2::ONE], 0.);
        assert_eq!(square.v[..4], [a, b, Vec2::ONE, c]);
        assert_eq!(square.n[..4], [Vec2::NEG_Y, Vec2::X, Vec2::Y, Vec2::NEG_X]);
    }
}
