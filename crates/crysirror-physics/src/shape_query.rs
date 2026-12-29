// SPDX-License-Identifier: MPL-2.0
//! Queries on one placed collider without constructing a simulation world.
use crate::{
    Pose, Shape,
    shapes::{build_shape, iso, point, validate_pose, vec3, vector},
};
use anyhow::{Result, ensure};
use glam::Vec3;
use rapier3d::prelude::{Isometry, Ray, SharedShape};

/// Contact normal (from triangle to center) and non-negative penetration
/// at the start of a query, including touching and separating motion.
/// The caller supplies a nondegenerate candidate in the same frame.
pub fn overlap_ball_triangle(
    center: Vec3, radius: f32, vertices: [Vec3; 3],
) -> Option<(Vec3, f32)> {
    use rapier3d::parry::shape::Triangle;
    if !radius.is_finite() || radius < 0. { return None; }
    let [a, b, c] = vertices;
    let tri = Triangle::new(point(a), point(b), point(c));
    triangle_start(&tri, center, radius, vertices)
        .map(|(normal, offset)| (normal, (radius - offset.length()).max(0.)))
}

fn triangle_start(
    tri: &rapier3d::parry::shape::Triangle,
    from: Vec3, radius: f32, [a,b,c]: [Vec3;3],
) -> Option<(Vec3, Vec3)> {
    use rapier3d::parry::query::PointQuery;
    let near = vec3(tri.project_local_point(&point(from), false).point.coords);
    let gap = from - near;
    (gap.length_squared() <= radius * radius).then(|| {
        let normal = gap.try_normalize().unwrap_or_else(|| (b-a).cross(c-a).normalize_or_zero());
        (normal, gap)
    })
}

/// Sweep a sphere over one already broad-phase-selected triangle. The return
/// fraction is relative to `delta`, not a world distance. Unlike constructing a
/// temporary TriMesh per candidate, both the ball and triangle are stack values.
pub fn sweep_ball_triangle(from: Vec3, delta: Vec3, radius: f32, vertices: [Vec3; 3], max_t: f32) -> Result<Option<(f32,Vec3)>> {
    use rapier3d::parry::{query::{cast_shapes,ShapeCastOptions},shape::{Ball,Triangle}};
    let [a,b,c]=vertices;
    let tri=Triangle::new(point(a),point(b),point(c));
    if let Some((n,_))=triangle_start(&tri, from, radius, vertices) {
        return Ok((n.dot(delta)<0.).then_some((0.,n)));
    }
    let pose=Isometry::translation(from.x,from.y,from.z);
    let hit=cast_shapes(&pose,&vector(delta),&Ball::new(radius),&Isometry::identity(),&vector(Vec3::ZERO),&tri,
        ShapeCastOptions::with_max_time_of_impact(max_t)).map_err(|_|anyhow::anyhow!("unsupported ball-triangle sweep"))?;
    Ok(hit.map(|h|(h.time_of_impact,vec3(*h.normal2))))
}

/// Stopping policy for a projected sphere sweep. Distances are in the
/// caller's coordinate system; closing is measured over the full delta.
#[derive(Clone, Copy, Debug)]
pub struct SweepRefinement {
    pub contact_distance: f32,
    pub min_closing: f32,
    pub max_iterations: u32,
}

/// Conservative advancement on a nondegenerate triangle. Return the
/// fraction of `delta` and the normal of the last separating plane. This
/// allows a caller to classify an edge on that plane rather than the
/// generic convex cast's simplex. At the initial pose a reachable gap
/// within `contact_distance` counts as touching only for inward motion.
pub fn sweep_ball_triangle_projected(
    from: Vec3,
    delta: Vec3,
    radius: f32,
    vertices: [Vec3; 3],
    max_t: f32,
    refinement: SweepRefinement,
) -> Option<(f32, Vec3)> {
    use rapier3d::parry::{query::PointQuery, shape::Triangle};
    let SweepRefinement { contact_distance, min_closing, max_iterations } = refinement;
    if !(radius >= 0. && radius.is_finite() && max_t >= 0.
        && contact_distance >= 0. && min_closing >= 0. && max_iterations > 0)
        || !from.is_finite() || !delta.is_finite()
    {
        return None;
    }
    let [a, b, c] = vertices;
    let tri = Triangle::new(point(a), point(b), point(c));
    let mut t = 0.;
    for i in 0..=max_iterations {
        let center = from + delta * t;
        let nearest = vec3(tri.project_local_point(&point(center), false).point.coords);
        let offset = center - nearest;
        let n = offset.try_normalize().or_else(|| (b-a).cross(c-a).try_normalize())?;
        let closing = -n.dot(delta);
        let gap = offset.length() - radius;
        if closing <= (if i == 0 { min_closing } else { 0. }) || gap > closing * (1. - t) {
            return None;
        }
        if i == 0 && gap <= contact_distance {
            return (gap <= closing * max_t).then_some((0., n));
        }
        let next = t + gap / closing;
        if next > max_t || !next.is_finite() {
            return None;
        }
        // The contact belongs to the sampled plane. The refined
        // bound is for rejection or the next projection, not its TOI.
        if gap <= contact_distance || i == max_iterations {
            return Some((t, n));
        }
        t = next;
    }
    None
}

#[derive(Clone)]
pub struct ShapeQuery {
    shape: SharedShape,
    pose: Isometry<f32>,
}

pub struct SurfaceHit {
    pub distance: f32,
    pub normal: Vec3,
    pub point: Vec3,
    /// Original triangle index and barycentric weights, when the ray hit a triangle mesh.
    pub triangle: Option<(u32, [f32; 3])>,
}

impl ShapeQuery {
    pub fn new(shape: &Shape, pose: Pose) -> Result<Self> {
        shape.validate()?;
        validate_pose(pose)?;
        Ok(Self {
            shape: build_shape(shape)?,
            pose: iso(pose),
        })
    }

    /// Place another instance while sharing the immutable shape and its spatial index.
    pub fn at_pose(&self, pose: Pose) -> Result<Self> {
        validate_pose(pose)?;
        Ok(Self {
            shape: self.shape.clone(),
            pose: iso(pose),
        })
    }

    /// World-space surface witnesses, outward normal on the target, and
    /// signed separation for each point of a primitive contact patch.
    pub fn contact_patch(&self, target: &Self, distance: f32,
        mut visit: impl FnMut(Vec3, Vec3, Vec3, f32)) -> Result<()> {
        use rapier3d::parry::query::{ContactManifold, DefaultQueryDispatcher, PersistentQueryDispatcher};
        ensure!(distance.is_finite() && distance >= 0.0, "invalid prediction distance");
        ensure!(self.shape.is_convex() && target.shape.is_convex(), "expected convex shapes");
        let mut patches: Vec<ContactManifold<(), ()>> = Vec::new();
        DefaultQueryDispatcher.contact_manifolds(
            &self.pose.inv_mul(&target.pose), self.shape.as_ref(), target.shape.as_ref(),
            distance, &mut patches, &mut None,
        ).map_err(|_| anyhow::anyhow!("unsupported contact manifold"))?;
        for patch in patches {
            let normal = vec3(target.pose.rotation * patch.local_n2);
            for point in patch.points.iter().filter(|p| p.dist < distance) {
                visit(vec3((self.pose * point.local_p1).coords),
                      vec3((target.pose * point.local_p2).coords), normal, point.dist);
            }
        }
        Ok(())
    }

    /// Minimum translation of this collider out of an overlapping target.
    pub fn separation(&self, target: &Self) -> Result<Option<(Vec3, f32)>> {
        let contact = rapier3d::parry::query::contact(
            &self.pose,
            self.shape.as_ref(),
            &target.pose,
            target.shape.as_ref(),
            0.0,
        )
        .map_err(|_| anyhow::anyhow!("unsupported physics shape contact"))?;
        Ok(contact
            .filter(|c| c.dist < 0.0)
            .map(|c| (vec3(*c.normal2), -c.dist)))
    }

    /// World-space minimum and maximum.
    pub fn bounds(&self) -> (Vec3, Vec3) {
        let bounds = self.shape.compute_aabb(&self.pose);
        (vec3(bounds.mins.coords), vec3(bounds.maxs.coords))
    }

    /// Points inside the solid project to themselves.
    pub fn closest_point(&self, p: Vec3) -> Vec3 {
        vec3(
            self.shape
                .project_point(&self.pose, &point(p), true)
                .point
                .coords,
        )
    }

    /// First surface reached from outside the solid, in world units.
    pub fn ray_from_outside(
        &self,
        origin: Vec3,
        direction: Vec3,
        max: f32,
        backfaces: bool,
    ) -> Option<SurfaceHit> {
        let direction = direction.try_normalize()?;
        if !origin.is_finite() || max.is_nan() || max < 0.0 {
            return None;
        }
        let ray = Ray::new(point(origin), vector(direction));
        if let Some(mesh) = self.shape.as_trimesh() {
            use rapier3d::parry::query::{
                details::local_ray_intersection_with_triangle, visitors::RayIntersectionsVisitor,
            };
            use rapier3d::prelude::FeatureId;
            let local = ray.inverse_transform_by(&self.pose);
            let mut closest = None;
            let mut limit = max;
            let mut intersect = |&i: &u32| {
                let tri = mesh.triangle(i);
                if let Some((hit, weights)) =
                    local_ray_intersection_with_triangle(&tri.a, &tri.b, &tri.c, &local)
                    && hit.time_of_impact <= limit
                    && (backfaces || hit.feature == FeatureId::Face(0))
                {
                    limit = hit.time_of_impact;
                    closest = Some(SurfaceHit {
                        distance: limit,
                        normal: vec3(self.pose.rotation * hit.normal),
                        point: origin + direction * limit,
                        triangle: Some((i, [weights.x, weights.y, weights.z])),
                    });
                }
                true
            };
            mesh.qbvh()
                .traverse_depth_first(&mut RayIntersectionsVisitor::new(
                    &local,
                    max,
                    &mut intersect,
                ));
            return closest;
        }
        if self.shape.contains_point(&self.pose, &point(origin)) {
            return None;
        }
        let hit = self
            .shape
            .cast_ray_and_get_normal(&self.pose, &ray, max, false)?;
        Some(SurfaceHit {
            distance: hit.time_of_impact,
            triangle: None,
            normal: vec3(hit.normal),
            point: origin + direction * hit.time_of_impact,
        })
    }

    pub fn intersects(&self, other: &Self) -> Result<bool> {
        rapier3d::parry::query::intersection_test(
            &self.pose,
            self.shape.as_ref(),
            &other.pose,
            other.shape.as_ref(),
        )
        .map_err(|_| anyhow::anyhow!("unsupported physics shape intersection"))
    }

    /// First impact of this moving shape with a stationary target. Coordinates
    /// and normal belong to the target surface, in world space.
    pub fn sweep(&self, direction: Vec3, max: f32, target: &Self) -> Result<Option<SurfaceHit>> {
        let Some(unit) = direction.try_normalize() else {
            return Ok(None);
        };
        ensure!(!max.is_nan() && max >= 0.0, "invalid sweep distance");
        if self.intersects(target)? {
            return Ok(None);
        }
        let hit = rapier3d::parry::query::cast_shapes(
            &self.pose,
            &vector(unit),
            self.shape.as_ref(),
            &target.pose,
            &vector(Vec3::ZERO),
            target.shape.as_ref(),
            rapier3d::parry::query::ShapeCastOptions::with_max_time_of_impact(max),
        )
        .map_err(|_| anyhow::anyhow!("unsupported shape sweep"))?;
        Ok(hit.map(|h| SurfaceHit {
            distance: h.time_of_impact,
            triangle: None,
            normal: vec3(target.pose.rotation * *h.normal2),
            point: vec3((target.pose * h.witness2).coords),
        }))
    }
}

#[cfg(test)]
mod initial_contact_tests {
    use super::*;

    #[test]
    fn projected_edge_keeps_the_normal_of_the_last_contact_plane() {
        let triangle = [-Vec3::X, Vec3::X, -Vec3::Z * 2.];
        let cast = |height, z, limit| sweep_ball_triangle_projected(
            Vec3::new(0., height, z), -Vec3::Y * 0.7, 0.15, triangle, limit,
            SweepRefinement { contact_distance: 0.01, min_closing: f32::EPSILON, max_iterations: 20 },
        );
        for (z, fraction, ny) in [(0.104, 0.34481183, 0.72233826),
                                  (0.1085, 0.35094652, 0.69314504),
                                  (0.14, 0.40932238, 0.41292918)] {
            let (t, n) = cast(0.35, z, 1.).unwrap();
            assert!((t - fraction).abs() < 1e-5 && (n.y - ny).abs() < 1e-5, "{z}: {t} {n:?}");
            assert!(cast(0.35, z, fraction - 0.001).is_none());
        }
        assert_eq!(cast(0.159, 0., 1.), Some((0., Vec3::Y)));
        assert_eq!(cast(0.159, 0., 0.01), None);
        assert!((cast(0.161, 0., 1.).unwrap().0 - 0.011 / 0.7).abs() < 1e-6);
        assert!(cast(0.9, 0., 1.).is_none());
    }

    #[test]
    fn stationary_contact_is_not_a_zero_length_sweep() {
        let triangle = [Vec3::ZERO, Vec3::Z * 2., Vec3::X * 2.];
        let center = Vec3::new(0.25, 0.375, 0.25);
        let (normal, depth) = overlap_ball_triangle(center, 0.5, triangle).unwrap();
        assert_eq!((normal, depth), (Vec3::Y, 0.125));
        for step in [Vec3::ZERO, Vec3::X, Vec3::Y] {
            assert!(sweep_ball_triangle(center, step, 0.5, triangle, 1.).unwrap().is_none());
        }
        let hit = sweep_ball_triangle(center, -Vec3::Y, 0.5, triangle, 1.).unwrap();
        assert_eq!(hit, Some((0., Vec3::Y)));
        assert!(overlap_ball_triangle(center, 0.25, triangle).is_none());
        let edge = Vec3::new(-0.3, 0.4, 0.7);
        let (n, d) = overlap_ball_triangle(edge, 0.6, triangle).unwrap();
        assert!(n.distance(Vec3::new(-0.6,0.8,0.)) < 1e-6 && (d-0.1).abs() < 1e-6);
    }
}
