// SPDX-License-Identifier: MPL-2.0
//! Shape handles reuse the value geometry routines. Queries on a handle
//! take world points, whereas mass and projected widths are in local space.
mod immersion;
use super::{
    polygon::{Polygon, Rigid},
    shapes::{Kind, Shape},
    *,
};
#[derive(Clone, Copy)]
enum Core {
    Round(Shape),
    Polygon(Polygon),
}
#[derive(Clone, Copy)]
pub(in super::super) struct Collider(Core, Option<[Vec2; 2]>);
impl Collider {
    pub fn read(kind: i32, e: &Engine, vm: &mut Runtime, v: &Value) -> R<Self> {
        Self::validated(kind, e, vm, v)?.ok_or_else(|| host("invalid body geometry"))
    }
    pub fn validated(kind: i32, e: &Engine, vm: &mut Runtime, v: &Value) -> R<Option<Self>> {
        let k = match kind {
            0 => Kind::Circle,
            1 => Kind::Capsule,
            2 => Kind::Segment,
            4 => Kind::Chain,
            3 => {
                let p = Polygon::read(e, vm, v)?;
                if p.count < 3 {
                    return Ok(None);
                }
                return Ok(Some(Self(Core::Polygon(p), None)));
            }
            _ => return Err(host("unknown collider kind")),
        };
        let s = Shape::read(k, e, vm, v)?;
        if !s.valid() {
            return Ok(None);
        }
        let ghosts = if k == Kind::Chain {
            let pair = [
                vec_field(e, vm, v, "m_Ghost1")?,
                vec_field(e, vm, v, "m_Ghost2")?,
            ];
            if pair.iter().any(|p| !p.is_finite()) {
                return Ok(None);
            }
            Some(pair)
        } else {
            None
        };
        Ok(Some(Self(Core::Round(s), ghosts)))
    }
    pub fn kind(&self) -> i32 {
        match self.0 {
            Core::Polygon(_) => 3,
            Core::Round(s) => match s.kind {
                Kind::Circle => 0,
                Kind::Capsule => 1,
                Kind::Segment => 2,
                Kind::Chain => 4,
            },
        }
    }
    pub fn mass(&self, density: f32) -> (f32, Vec2, f32) {
        match self.0 {
            Core::Polygon(p) => p.mass(density),
            Core::Round(s) => s.mass(density),
        }
    }
    // Unity 6000.7 Linux, 0x15e1b44–0x15e2174. The incident speed is
    // measured at the shape centroid, but the centre of pressure for a
    // polygon is evaluated separately on each exposed edge.
    pub fn wind_load(&self, rot: Vec2, center: Vec2, air: Vec2, lift: f32) -> Option<(Vec2, f32)> {
        if matches!(self.kind(), 2 | 4) {
            return None;
        }
        let pressure = 0.5 * 1.225 * air.length_squared();
        let dir = air.normalize_or_zero();
        let load = |n: Vec2, width: f32| {
            let transverse = dir.perp() * (lift * n.perp_dot(dir));
            (dir + transverse) * (pressure * width)
        };
        let lever = |p: Vec2| rot.rotate(p - center);
        Some(match self.0 {
            Core::Round(s) => {
                let offset = lever(self.center());
                if s.kind == Kind::Circle {
                    let f = dir * (pressure * 2.0 * s.r);
                    (f, offset.perp_dot(f))
                } else {
                    let axis = rot.rotate(s.b - s.a);
                    let mut n = axis.normalize_or_zero().perp();
                    if n.dot(dir) > 0.0 {
                        n = -n;
                    }
                    let f = load(n, 2.0 * s.r + axis.perp_dot(dir).abs());
                    (f, (offset + n * s.r).perp_dot(f))
                }
            }
            Core::Polygon(p) => {
                let mut net = Vec2::ZERO;
                let mut moment = 0.0;
                for (a, b) in p.edges() {
                    let edge = rot.rotate(b - a);
                    let width = edge.perp_dot(dir);
                    if width > 0.0 {
                        let f = load(-edge.normalize_or_zero().perp(), width);
                        net += f;
                        moment += lever((a + b) * 0.5).perp_dot(f);
                    }
                }
                (net, moment)
            }
        })
    }
    pub fn center(&self) -> Vec2 {
        match self.0 {
            Core::Polygon(p) => p.c,
            Core::Round(s) => (s.a + s.b) * 0.5,
        }
    }
    pub fn bounds(&self, pos: Vec2, rot: Vec2) -> (Vec2, Vec2) {
        let t = Rigid { p: pos, r: rot };
        match self.0 {
            Core::Polygon(p) => p.bounds(t),
            Core::Round(s) => {
                let (a, b, r) = (t.apply(s.a, false), t.apply(s.b, false), Vec2::splat(s.r));
                (a.min(b) - r, a.max(b) + r)
            }
        }
    }
    // Linux 6000.7 0x1677d1b..0x1677e3d and 0x15dd3f0.
    pub fn perimeter(&self) -> f32 {
        match self.0 {
            Core::Polygon(p) => p.edges().map(|(a, b)| a.distance(b)).sum::<f32>() + TAU * p.radius,
            Core::Round(s) => 2. * s.a.distance(s.b) + TAU * s.r,
        }
    }
    // 6000.7 Linux 0x15d934e..15d94fe: polygon rounding is excluded.
    // A capsule/segment uses half its axis length, plus any capsule radius.
    pub fn proxy_margin(&self, limit: f32) -> f32 {
        let extent = match self.0 {
            Core::Round(s) => s.a.distance(s.b) * 0.5 + s.r,
            Core::Polygon(p) => p.v[..p.count].iter()
                .map(|v| v.distance_squared(p.c))
                .fold(0.0, f32::max)
                .sqrt(),
        };
        (extent * 0.125).min(limit)
    }

    /// Farthest distance from the local center of mass to the shape surface.
    pub fn outer_extent(&self, center: Vec2) -> f32 {
        match self.0 {
            Core::Round(s) => center.distance(s.a).max(center.distance(s.b)) + s.r,
            Core::Polygon(p) => {
                p.v[..p.count]
                    .iter()
                    .map(|v| v.distance(center))
                    .fold(0.0, f32::max)
                    + p.radius
            }
        }
    }
    // 0x15dd5c0. Inner radius is measured about the shape centroid.
    pub fn inner_extent(&self) -> f32 {
        match self.0 {
            Core::Round(s) => s.r,
            Core::Polygon(p) => {
                p.v[..p.count]
                    .iter()
                    .zip(&p.n)
                    .map(|(vertex, n)| (*vertex - p.c).dot(*n))
                    .fold(f32::INFINITY, f32::min)
                    + p.radius
            }
        }
    }
    // Linux 6000.7 0x15c23ab. A chain segment is one-sided. Reject
    // approaches from its back and motion away from the blocking face.
    pub fn faces_sweep(
        &self,
        edge: Travel,
        mover: Travel,
        center: Vec2,
        threshold: f32,
        extent: f32,
        slop: f32,
    ) -> bool {
        let Core::Round(s) = self.0 else { return true };
        if s.kind != Kind::Chain {
            return true;
        }
        let (origin, r) = edge.pose(1.);
        let a = origin + r.rotate(s.a);
        let d = r.rotate(s.b - s.a);
        if d.length() <= slop {
            return true;
        }
        let axis = d.normalize();
        let offset = |t| {
            let (p, rot) = mover.pose(t);
            (p + rot.rotate(center) - a).perp_dot(axis)
        };
        let (start, end) = (offset(0.), offset(1.));
        let tol = 0.25 * (2. * threshold).min(1.) * extent;
        start >= 0. && !(end > tol && start - end < tol)
    }
    pub fn width(&self, axis: Vec2) -> f32 {
        match self.0 {
            Core::Polygon(p) => {
                let (lo, hi) = p.v[..p.count]
                    .iter()
                    .map(|v| v.dot(axis))
                    .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), x| {
                        (lo.min(x), hi.max(x))
                    });
                hi - lo + 2. * p.radius
            }
            Core::Round(s) => (s.b - s.a).dot(axis).abs() + 2. * s.r,
        }
    }
    pub fn point(&self, pos: Vec2, rot: Vec2, point: Vec2) -> (bool, Vec2) {
        let t = Rigid { p: pos, r: rot };
        let q = t.apply(point, true);
        let (inside, nearest) = match self.0 {
            Core::Round(s) => (
                matches!(s.kind, Kind::Circle | Kind::Capsule)
                    && s.axis_point(q).distance_squared(q) <= s.r * s.r,
                s.closest(q),
            ),
            Core::Polygon(p) => {
                let (w, d) = p.project(q);
                if d <= p.radius {
                    (true, q)
                } else {
                    (false, w + (q - w) * (p.radius / d))
                }
            }
        };
        (
            inside,
            if inside {
                point
            } else {
                t.apply(nearest, false)
            },
        )
    }
    // Return the winning handle, preserving the first edge for equal fractions.
    pub fn chain_cast(
        edges: impl Iterator<Item = (u64, Self)>,
        pos: Vec2,
        rot: Vec2,
        ray: bool,
        e: &Engine,
        vm: &mut Runtime,
        a: &[Value],
    ) -> R<u64> {
        let motion = sweep::Motion::read(e, vm, &a[1], ray)?;
        let mut hit = sweep::Result2d::default();
        let mut key = 0;
        let t = Rigid { p: pos, r: rot };
        for (id, c) in edges {
            let Core::Round(mut edge) = c.0 else {
                return Err(host("invalid chain segment"));
            };
            edge.a = t.apply(edge.a, false);
            edge.b = t.apply(edge.b, false);
            let candidate = if ray {
                motion.chain_ray(edge)
            } else {
                motion.cast(&[edge.a, edge.b], 0.)
            };
            if hit.nearer(candidate) {
                key = id;
            }
        }
        hit.write(e, vm, &a[3])?;
        Ok(key)
    }
    pub fn cast(
        &self,
        pos: Vec2,
        rot: Vec2,
        ray: bool,
        e: &Engine,
        vm: &mut Runtime,
        a: &[Value],
    ) -> R<()> {
        let motion = sweep::Motion::read(e, vm, &a[1], ray)?;
        self.cast_result(pos, rot, motion, ray).write(e, vm, &a[2])
    }
}

// A convex core Minkowski-summed with a disk. Face normals separate
// polygons, while curved ends also need the axes through vertex pairs.
#[derive(Clone, Copy, Default)]
pub(in super::super) struct ClipPoint {
    pub point: Vec2,
    pub separation: f32,
    pub feature: u16,
}
pub(in super::super) struct Patch {
    pub normal: Vec2,
    pub points: [ClipPoint; 2],
    pub count: usize,
}

// The incident edge may be tilted relative to the reference face. Keep
// both heights so that clipping against the face limits doesn't turn a
// single-corner impact into a two-point collision.
#[derive(Clone, Copy)]
struct Edge {
    v: [Vec2; 2],
    idx: [usize; 2],
}
impl Edge {
    fn at(self, t: f32, axis: Vec2) -> (Vec2, usize) {
        let [a, b] = self.v;
        let span = (b - a).dot(axis);
        if span <= f32::EPSILON {
            return (a, self.idx[0]);
        }
        let u = ((t - a.dot(axis)) / span).clamp(0., 1.);
        (a.lerp(b, u), self.idx[usize::from(u > 0.5)])
    }
}
struct Hull {
    v: [Vec2; 8],
    len: usize,
    radius: f32,
    chain: bool,
}
impl Hull {
    fn points(&self) -> &[Vec2] {
        &self.v[..self.len]
    }
    fn project(&self, n: Vec2) -> (f32, f32) {
        self.points()
            .iter()
            .map(|p| p.dot(n))
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), x| {
                (x.min(a), x.max(b))
            })
    }
    fn edge(&self, n: Vec2, t: Vec2) -> Edge {
        let mut i = 0;
        for k in 1..self.len {
            if self.v[k].dot(n) > self.v[i].dot(n) {
                i = k;
            }
        }
        let mut j = i;
        let mut best = 0.;
        for k in [(i + self.len - 1) % self.len, (i + 1) % self.len] {
            let d = (self.v[k] - self.v[i]).normalize_or_zero();
            let alignment = d.dot(t).abs();
            if alignment > best {
                best = alignment;
                j = k;
            }
        }
        if self.v[i].dot(t) > self.v[j].dot(t) {
            std::mem::swap(&mut i, &mut j);
        }
        Edge {
            v: [self.v[i], self.v[j]],
            idx: [i, j],
        }
    }
    fn clip(&self, other: &Self, n: Vec2, depth: f32, margin: f32) -> Patch {
        let axis = n.perp();
        let a = self.edge(n, axis);
        let b = other.edge(-n, axis);
        let lo = a.v[0].dot(axis).max(b.v[0].dot(axis));
        let hi = a.v[1].dot(axis).min(b.v[1].dot(axis));
        let mut patch = Patch {
            normal: n,
            points: Default::default(),
            count: 0,
        };
        // A support vertex on each hull also covers the circular caps when
        // the closest features are disjoint along the tangent.
        let mut ia = 0;
        let mut ib = 0;
        for k in 1..self.len {
            if self.v[k].dot(n) > self.v[ia].dot(n) {
                ia = k
            }
        }
        for k in 1..other.len {
            if other.v[k].dot(n) < other.v[ib].dot(n) {
                ib = k
            }
        }
        let numerical = 4. * f32::EPSILON * lo.abs().max(hi.abs()).max(1.);
        if hi >= lo
            && (self.len == 1
                || other.len == 1
                || (a.v[1] - a.v[0]).dot(n).abs() <= numerical
                || (b.v[1] - b.v[0]).dot(n).abs() <= numerical)
        {
            for (k, t) in [lo, hi].into_iter().enumerate() {
                if k == 1 && hi - lo <= numerical {
                    break;
                }
                let (va, ai) = a.at(t, axis);
                let (vb, bi) = b.at(t, axis);
                let sa = va + n * self.radius;
                let sb = vb - n * other.radius;
                let separation = (sb - sa).dot(n);
                if separation > margin.max(numerical) {
                    continue;
                }
                // One byte per hull vertex. Clip at the opposite ends
                // of the two incident edges, preserving the feature pair
                // even as the clipped endpoint changes during sliding.
                let feature = if self.len == 1 || other.len == 1 {
                    (ai << 8) | bi
                } else {
                    (a.idx[k] << 8) | b.idx[1 - k]
                };
                patch.points[patch.count] = ClipPoint {
                    point: (sa + sb) * 0.5,
                    separation,
                    feature: feature as u16,
                };
                patch.count += 1;
            }
        }
        if patch.count == 0 {
            patch.points[0] = ClipPoint {
                point: (self.v[ia] + other.v[ib] + n * (self.radius - other.radius)) * 0.5,
                separation: -depth,
                feature: ((ia << 8) | ib) as u16,
            };
            patch.count = 1;
        }
        patch
    }
    fn backface(&self, n: Vec2) -> bool {
        self.chain && (self.v[1] - self.v[0]).perp_dot(n) > 0.
    }
    #[cfg(test)]
    fn contact(&self, other: &Self) -> Option<(Vec2, Vec2, f32)> {
        let patch = self.overlap(other, 0.)?;
        let p = patch.points[0];
        let q = patch.points[patch.count - 1];
        Some((
            patch.normal,
            (p.point + q.point) * 0.5,
            -p.separation.min(q.separation),
        ))
    }
    fn overlap(&self, other: &Self, margin: f32) -> Option<Patch> {
        let mut normal = Vec2::X;
        let mut depth = f32::INFINITY;
        let mut axis = |d: Vec2| -> Option<()> {
            let Some(n) = d.try_normalize() else {
                return Some(());
            };
            let (lo, hi) = self.project(n);
            let (a, b) = other.project(n);
            let radius = self.radius + other.radius;
            let forward = hi - a + radius;
            let back = b - lo + radius;
            if forward < -margin || back < -margin {
                return None;
            }
            if forward.min(back) < depth {
                normal = if forward < back { n } else { -n };
                depth = forward.min(back);
            }
            Some(())
        };
        for h in [self, other] {
            if h.len > 1 {
                for i in 0..h.len {
                    axis((h.v[i] - h.v[(i + 1) % h.len]).perp())?
                }
            }
        }
        if self.len <= 2 || other.len <= 2 {
            for &p in self.points() {
                for &q in other.points() {
                    axis(q - p)?
                }
            }
        }
        if self.backface(normal) || other.backface(-normal) {
            return None;
        }
        if depth == f32::INFINITY {
            depth = self.radius + other.radius;
        }
        Some(self.clip(other, normal, depth, margin))
    }
}
impl Collider {
    fn hull(&self, p: Vec2, r: Vec2) -> Hull {
        match self.0 {
            Core::Round(s) => {
                let mut v = [Vec2::ZERO; 8];
                v[0] = p + r.rotate(s.a);
                v[1] = p + r.rotate(s.b);
                Hull {
                    v,
                    len: if s.kind == Kind::Circle { 1 } else { 2 },
                    radius: s.r,
                    chain: s.kind == Kind::Chain,
                }
            }
            Core::Polygon(poly) => {
                let poly = poly.transform(Rigid { p, r }, false);
                Hull {
                    v: poly.v,
                    len: poly.count,
                    radius: poly.radius,
                    chain: false,
                }
            }
        }
    }
    pub fn query_geometry(&self, origin: Vec2) -> sweep::Motion {
        self.mover_at(origin, Vec2::X)
    }
    pub fn mover_at(&self, pos: Vec2, rot: Vec2) -> sweep::Motion {
        let h = self.hull(pos, rot);
        sweep::Motion::stationary(h.v, h.len, h.radius)
    }
    pub fn mover_plane(
        &self,
        pos: Vec2,
        rot: Vec2,
        motion: sweep::Motion,
    ) -> Option<(Vec2, Vec2, f32)> {
        let h = self.hull(pos, rot);
        let plane = motion.plane(h.points(), h.radius)?;
        (!h.backface(plane.1)).then_some(plane)
    }
    pub fn query_overlap(&self, pos: Vec2, rot: Vec2, motion: sweep::Motion) -> bool {
        let h = self.hull(pos, rot);
        motion.overlaps(h.points(), h.radius)
    }
    pub fn world_cast(
        &self,
        pos: Vec2,
        rot: Vec2,
        motion: sweep::Motion,
        ray: bool,
    ) -> Option<(f32, Vec2, Vec2)> {
        self.cast_result(pos, rot, motion, ray).world_hit()
    }
    fn cast_result(
        &self,
        pos: Vec2,
        rot: Vec2,
        motion: sweep::Motion,
        ray: bool,
    ) -> sweep::Result2d {
        if !ray {
            let h = self.hull(pos, rot);
            return motion.cast(h.points(), h.radius);
        }
        let t = Rigid { p: pos, r: rot };
        match self.0 {
            Core::Polygon(p) => {
                let p = p.transform(t, false);
                motion.polygon_ray(&p.v[..p.count], &p.n[..p.count], p.radius)
            }
            Core::Round(mut s) => {
                s.a = t.apply(s.a, false);
                s.b = t.apply(s.b, false);
                motion.shape_ray(s)
            }
        }
    }
    // One-sided chains share endpoints. A point in an adjacent edge's
    // Voronoi region belongs to that edge (Player 15d4880 for circles).
    fn accepts_chain(&self, pose: (Vec2, Vec2), other: &Hull) -> bool {
        let Some([prev, next]) = self.1 else {
            return true;
        };
        let Core::Round(s) = self.0 else {
            unreachable!()
        };
        let (p, r) = pose;
        let a = p + r.rotate(s.a);
        let b = p + r.rotate(s.b);
        let edge = b - a;
        let before = r.rotate(s.a - prev);
        let after = r.rotate(next - s.b);
        let points = other.points();
        if points.iter().all(|&v| edge.perp_dot(v - a) > 0.) {
            return false;
        }
        if points
            .iter()
            .all(|&v| edge.dot(v - a) <= 0. && before.dot(v - a) <= 0.)
        {
            return false;
        }
        !points
            .iter()
            .all(|&v| edge.dot(v - b) >= 0. && after.dot(v - b) > 0.)
    }
    pub fn query_pair(
        &self,
        pose: (Vec2, Vec2),
        other: &Self,
        other_pose: (Vec2, Vec2),
    ) -> Option<Patch> {
        if matches!(self.kind(), 2 | 4) && matches!(other.kind(), 2 | 4) {
            return None;
        }
        let a = self.hull(pose.0, pose.1);
        let b = other.hull(other_pose.0, other_pose.1);
        if !self.accepts_chain(pose, &b) || !other.accepts_chain(other_pose, &a) {
            return None;
        }
        // Four linear slops of speculative separation (15d4e85).
        let mut patch = a.overlap(&b, 0.02)?;
        if a.len == 1 && b.len == 1 && a.v[0] == b.v[0] {
            patch.normal = Vec2::ZERO;
            patch.points[0].point = a.v[0];
        }
        if a.len == 1 || b.len == 1 {
            patch.points[0].feature = 0;
        }
        Some(patch)
    }
    pub fn contact(
        &self,
        pose: (Vec2, Vec2),
        other: &Self,
        other_pose: (Vec2, Vec2),
        margin: f32,
    ) -> Option<Patch> {
        self.hull(pose.0, pose.1)
            .overlap(&other.hull(other_pose.0, other_pose.1), margin)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn hull(pts: &[Vec2], radius: f32) -> Hull {
        let mut v = [Vec2::ZERO; 8];
        v[..pts.len()].copy_from_slice(pts);
        Hull {
            v,
            len: pts.len(),
            radius,
            chain: false,
        }
    }
    #[test]
    fn clip_preserves_tilt_and_drops_the_lifted_endpoint() {
        let floor = hull(&[Vec2::new(-3., 0.), Vec2::new(3., 0.)], 0.);
        let tilted = |h| {
            hull(
                &[
                    Vec2::new(-1., -0.2),
                    Vec2::new(1., h),
                    Vec2::new(1., 2.),
                    Vec2::new(-1., 2.),
                ],
                0.,
            )
        };
        let p = floor.overlap(&tilted(-0.1), 0.).unwrap();
        assert_eq!(p.count, 2);
        assert_ne!(p.points[0].feature, p.points[1].feature);
        assert!((p.points[0].separation + p.points[1].separation + 0.3).abs() < 1e-5);
        let single = floor.overlap(&tilted(0.1), 0.).unwrap();
        assert_eq!(single.count, 1);
        assert!((single.points[0].point.x + 1.).abs() < 1e-5);
        assert!(
            p.points
                .iter()
                .any(|p| p.feature == single.points[0].feature)
        );
    }
    #[test]
    fn rounded_edge_and_corner_contacts() {
        let slab = hull(&[Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y], 0.);
        assert!(slab.contact(&hull(&[Vec2::splat(1.4)], 0.5)).is_none());
        let (n, p, depth) = slab.contact(&hull(&[Vec2::new(0.5, 1.25)], 0.5)).unwrap();
        assert_eq!(n, Vec2::Y);
        assert_eq!(p, Vec2::new(0.5, 0.875));
        assert_eq!(depth, 0.25);
    }
    #[test]
    fn parallel_capsule_and_segment_use_overlap_midpoint() {
        let a = hull(&[Vec2::ZERO, Vec2::X * 4.], 0.);
        let b = hull(&[Vec2::new(1., 0.5), Vec2::new(2., 0.5)], 1.);
        let (n, p, d) = a.contact(&b).unwrap();
        assert_eq!((n, p, d), (Vec2::Y, Vec2::new(1.5, -0.25), 0.5));
        let (rev, q, _) = b.contact(&a).unwrap();
        assert_eq!((rev, q), (-n, p));
    }
}
