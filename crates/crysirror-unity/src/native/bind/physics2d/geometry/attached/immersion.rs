// SPDX-License-Identifier: MPL-2.0
//! Submerged area and first moment in body coordinates. A local clipping
//! plane keeps the result accurate far from the origin.
use super::*;

#[derive(Default)]
struct Section {
    area: f32,
    moment: Vec2,
}

struct Plane {
    normal: Vec2,
    height: f32,
}
impl Plane {
    fn depth(&self, p: Vec2) -> f32 {
        self.height - self.normal.dot(p)
    }

    fn disk(&self, center: Vec2, radius: f32) -> Section {
        let d = self.depth(center);
        if d <= -radius {
            return Section::default();
        }
        if d >= radius {
            let area = std::f32::consts::PI * radius * radius;
            return Section {
                area,
                moment: center * area,
            };
        }
        // Integrate the circular segment directly. Keep the moment rather
        // than dividing by a nearly zero area at the edge of the surface.
        let r = f64::from(radius);
        let y = f64::from(d);
        let x = (r * r - y * y).sqrt();
        let area = (r * r * (-y / r).acos() + x * y) as f32;
        let moment = center * area - self.normal * ((2.0 / 3.0) * x * x * x) as f32;
        Section { area, moment }
    }

    fn polygon(&self, vertices: &[Vec2]) -> Section {
        // One half-space clip of a convex eight-vertex polygon adds at
        // most one vertex. Accumulate triangles as the edges are clipped.
        let mut section = Section::default();
        let mut root = None;
        let mut last = Vec2::ZERO;
        let mut emit = |p: Vec2| {
            if let Some(o) = root {
                let a: Vec2 = last - o;
                let area = 0.5 * a.perp_dot(p - o);
                section.area += area;
                section.moment += (o + last + p) * (area / 3.0);
            } else {
                root = Some(p);
            }
            last = p;
        };
        let mut prev = vertices[vertices.len() - 1];
        let mut h0 = self.depth(prev);
        for &p in vertices {
            let h1 = self.depth(p);
            if (h0 > f32::EPSILON) != (h1 > f32::EPSILON) {
                emit(prev.lerp(p, (h0 / (h0 - h1)).clamp(0.0, 1.0)));
            }
            if h1 > f32::EPSILON {
                emit(p);
            }
            prev = p;
            h0 = h1;
        }
        section
    }
}
impl Collider {
    // Linux 6000.7, 0x14fe1ea–0x14fec70, polygon helper 0x14ff230.
    pub fn displaced(&self, normal: Vec2, height: f32) -> (f32, Vec2) {
        let plane = Plane { normal, height };
        let section = match self.0 {
            Core::Polygon(mut p) => {
                // The player expands the convex core along the adjacent
                // normals' bisector, including for non-rectangular corners.
                if p.radius > 0.0 {
                    for i in 0..p.count {
                        let prev = (p.count + i - 1) % p.count;
                        p.v[i] += (p.n[prev] + p.n[i]).normalize_or_zero() * (1.412 * p.radius);
                    }
                }
                plane.polygon(&p.v[..p.count])
            }
            Core::Round(s) if s.kind == Kind::Circle => plane.disk(s.a, s.r),
            Core::Round(s) if s.kind == Kind::Capsule => {
                let axis = s.b - s.a;
                if axis.length() < f32::EPSILON {
                    plane.disk(self.center(), s.r)
                } else {
                    let side = axis.normalize().perp() * s.r;
                    let mut all = plane.polygon(&[s.a + side, s.a - side, s.b - side, s.b + side]);
                    // The player gives each clipped end disk half weight.
                    for end in [s.a, s.b] {
                        let cap = plane.disk(end, s.r);
                        all.area += cap.area * 0.5;
                        all.moment += cap.moment * 0.5;
                    }
                    all
                }
            }
            Core::Round(_) => Section::default(),
        };
        (section.area, section.moment)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_disk_and_complementary_caps_conserve_area_and_moment() {
        let plane = Plane {
            normal: Vec2::Y,
            height: 0.0,
        };
        let half = plane.disk(Vec2::ZERO, 1.0);
        assert!((half.area - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
        assert!((half.moment.y + 2.0 / 3.0).abs() < 1e-6);
        let c = Vec2::new(2.0, 0.65);
        let a = plane.disk(c, 1.0);
        let b = Plane {
            normal: -Vec2::Y,
            height: 0.0,
        }
        .disk(c, 1.0);
        assert!((a.area + b.area - std::f32::consts::PI).abs() < 1e-6);
        assert!((a.moment + b.moment - c * std::f32::consts::PI).length() < 1e-6);
    }

    #[test]
    fn oblique_surface_through_box_corners() {
        let plane = Plane {
            normal: Vec2::ONE.normalize(),
            height: 0.0,
        };
        let half = plane.polygon(&[
            -Vec2::ONE,
            Vec2::new(1., -1.),
            Vec2::ONE,
            Vec2::new(-1., 1.),
        ]);
        assert!((half.area - 2.0).abs() < 1e-6);
        assert!((half.moment + Vec2::splat(2.0 / 3.0)).length() < 1e-6);
    }
}
