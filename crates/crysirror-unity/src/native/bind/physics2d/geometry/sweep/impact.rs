// SPDX-License-Identifier: MPL-2.0
//! Two independent center-of-mass sweeps. The ordinary shape cast assumes
//! fixed orientations and cannot be used when a separating face rotates.
//! Linux 6000.7 0x15790d0: distance at the lower bound, then push back
//! the upper bound against the current simplex's separating feature.
use super::*;

#[derive(Clone, Copy)]
struct Sweep {
    vertices: [Vec2; 8],
    count: usize,
    radius: f32,
    com: Vec2,
    from: Vec2,
    to: Vec2,
    r0: Vec2,
    r1: Vec2,
}
impl Sweep {
    fn read(e: &Engine, vm: &mut Runtime, v: &Value, proxy: &str, sweep: &str) -> R<Self> {
        let (vertices, count, radius) = proxy_points(e, vm, &member(vm, v, proxy)?)?;
        let s = member(vm, v, sweep)?;
        let com = vec_field(e, vm, &s, "m_LocalCOM")?;
        let from = vec_field(e, vm, &s, "m_PositionStart")?;
        let to = vec_field(e, vm, &s, "m_PositionEnd")?;
        let r0 = direction(e, vm, &member(vm, &s, "m_RotationStart")?)?;
        let r1 = direction(e, vm, &member(vm, &s, "m_RotationEnd")?)?;
        if !com.is_finite()
            || !from.is_finite()
            || !to.is_finite()
            || !normalized(r0)
            || !normalized(r1)
        {
            return Err(host("invalid shape sweep"));
        }
        Ok(Self {
            vertices,
            count,
            radius,
            com,
            from,
            to,
            r0,
            r1,
        })
    }
    fn rotation(&self, t: f32) -> Vec2 {
        ((1. - t) * self.r0 + t * self.r1).normalize_or_zero()
    }
    fn at(&self, t: f32) -> [Vec2; 8] {
        let p = (1. - t) * self.from + t * self.to;
        let r = self.rotation(t);
        let mut out = self.vertices;
        for x in &mut out[..self.count] {
            *x = p + r.rotate(*x - self.com);
        }
        out
    }
    fn vertex(&self, t: f32, i: usize) -> Vec2 {
        (1. - t) * self.from + t * self.to + self.rotation(t).rotate(self.vertices[i] - self.com)
    }
}
enum Axis {
    Points(Vec2),
    FaceA(Vec2, usize),
    FaceB(Vec2, usize),
}
impl Axis {
    fn new(cache: &Simplex, d: Vec2, a: &Sweep, b: &Sweep, t: f32) -> Self {
        let [u, v, _] = cache.v;
        if cache.len == 1 {
            return Self::Points(d.normalize_or_zero());
        }
        let face = |edge: Vec2, r: Vec2| {
            let n = edge.perp().normalize_or_zero();
            inverse(r).rotate(if n.dot(d) < 0. { -n } else { n })
        };
        if u.indices.0 == v.indices.0 {
            Self::FaceB(face(v.b - u.b, b.rotation(t)), u.indices.1)
        } else {
            Self::FaceA(face(v.a - u.a, a.rotation(t)), u.indices.0)
        }
    }
    fn normal(&self, a: &Sweep, b: &Sweep, t: f32) -> Vec2 {
        match *self {
            Self::Points(n) => n,
            Self::FaceA(n, _) => a.rotation(t).rotate(n),
            Self::FaceB(n, _) => b.rotation(t).rotate(n),
        }
    }
    fn support(&self, a: &Sweep, b: &Sweep, t: f32) -> (usize, usize) {
        let n = self.normal(a, b, t);
        let i = match *self {
            Self::FaceA(_, i) => i,
            _ => extreme(&a.vertices[..a.count], inverse(a.rotation(t)).rotate(n)),
        };
        let j = match *self {
            Self::FaceB(_, j) => j,
            _ => extreme(&b.vertices[..b.count], inverse(b.rotation(t)).rotate(-n)),
        };
        (i, j)
    }
    fn separation(&self, a: &Sweep, b: &Sweep, t: f32, (i, j): (usize, usize)) -> f32 {
        (b.vertex(t, j) - a.vertex(t, i)).dot(self.normal(a, b, t))
    }
}
#[derive(Debug)]
struct Impact {
    state: i32,
    fraction: f32,
    point: Vec2,
    normal: Vec2,
}
impl Impact {
    fn status(state: i32, fraction: f32) -> Self {
        Self {
            state,
            fraction,
            point: Vec2::ZERO,
            normal: Vec2::ZERO,
        }
    }
    fn hit(fraction: f32, pair: Witness, a: &Sweep, b: &Sweep) -> Self {
        let normal = pair.gap().normalize_or_zero();
        let point = 0.5 * ((pair.a + a.radius * normal) + (pair.b - b.radius * normal));
        Self {
            state: 3,
            fraction,
            point,
            normal,
        }
    }
}
fn impact(a: &Sweep, b: &Sweep, limit: f32, slop: f32) -> Impact {
    let target = (a.radius + b.radius - slop).max(slop);
    let tolerance = 0.25 * slop;
    let mut start = 0.;
    let mut cache = Simplex::default();
    for _ in 0..LIMIT {
        let witness = cache.distance(&a.at(start)[..a.count], &b.at(start)[..b.count], Vec2::ZERO);
        let gap = witness.gap();
        if gap.length_squared() == 0. {
            return Impact::status(2, 0.);
        }
        if gap.length() <= target + tolerance {
            return Impact::hit(start, witness, a, b);
        }
        let axis = Axis::new(&cache, gap, a, b, start);
        let mut upper = limit;
        for _ in 0..8 {
            let features = axis.support(a, b, upper);
            let sep = |time| axis.separation(a, b, time, features);
            let mut right = sep(upper);
            if right > target + tolerance {
                return Impact::status(4, limit);
            }
            if right > target - tolerance {
                start = upper;
                break;
            }
            let mut left = sep(start);
            if left < target - tolerance {
                return Impact::status(1, start);
            }
            if left <= target + tolerance {
                return Impact::hit(start, witness, a, b);
            }
            // Hold the features fixed during a root solve. Re-select them
            // afterwards since the closest vertex may have changed.
            let (mut lo, mut hi) = (start, upper);
            for step in 0..50 {
                let t = if step % 2 == 0 {
                    0.5 * (lo + hi)
                } else {
                    lo + (target - left) * (hi - lo) / (right - left)
                };
                let distance = sep(t);
                if (distance - target).abs() < tolerance {
                    upper = t;
                    break;
                }
                if distance > target {
                    lo = t;
                    left = distance;
                } else {
                    hi = t;
                    right = distance;
                }
            }
        }
    }
    Impact::status(1, start)
}

pub(in super::super) fn query(e: &Engine, vm: &mut Runtime, args: &[Value]) -> R<()> {
    let v = &args[0];
    let a = Sweep::read(e, vm, v, "m_ShapeProxyA", "m_ShapeSweepA")?;
    let b = Sweep::read(e, vm, v, "m_ShapeProxyB", "m_ShapeSweepB")?;
    let limit = f32_arg(&member(vm, v, "m_MaxFraction")?)?;
    if !limit.is_finite() || !(0.0..=1.0).contains(&limit) {
        return Err(host("invalid sweep interval"));
    }
    let slop = crate::native::bind::physics2d::low_level::settings::linear_slop(e)?;
    let hit = impact(&a, &b, limit, slop);
    let point = e.layouts.new_vec2(vm, hit.point)?;
    let normal = e.layouts.new_vec2(vm, hit.normal)?;
    put_fields(
        vm,
        &args[1],
        &[
            ("m_Point", point),
            ("m_Normal", normal),
            ("m_Fraction", Value::F32(hit.fraction)),
            ("m_ImpactState", Value::I32(hit.state)),
        ],
    )
}

// The automatic solver and the public PhysicsQuery use the same convex
// time-of-impact routine. Interpolate the centre of mass, not the origin.
#[derive(Clone, Copy)]
pub(in super::super::super) struct Travel {
    pub com: Vec2,
    pub from: Vec2,
    pub to: Vec2,
    pub r0: Vec2,
    pub r1: Vec2,
}
impl Travel {
    pub fn pose(self, t: f32) -> (Vec2, Vec2) {
        let r = self.r0.lerp(self.r1, t).normalize_or_zero();
        (self.from.lerp(self.to, t) - r.rotate(self.com), r)
    }
    fn shape(self, c: &Collider) -> Sweep {
        let m = c.query_geometry(Vec2::ZERO);
        Sweep {
            vertices: m.vertices,
            count: m.len,
            radius: m.radius,
            com: self.com,
            from: self.from,
            to: self.to,
            r0: self.r0,
            r1: self.r1,
        }
    }
    pub fn first_hit(
        self,
        a: &Collider,
        other: Self,
        b: &Collider,
        limit: f32,
        slop: f32,
    ) -> Option<(f32, Vec2, Vec2)> {
        let fixed = self.shape(a);
        let mut moving = other.shape(b);
        let mut hit = impact(&fixed, &moving, limit, slop);
        // Player 0x15c2812: when initially touching, retry with the
        // moving shape's centroid and a quarter of its inner extent.
        if hit.fraction == 0. {
            moving.vertices[0] = b.center();
            moving.count = 1;
            moving.radius = b.inner_extent() * 0.25;
            hit = impact(&fixed, &moving, limit, slop);
        }
        (hit.state == 3 && hit.fraction > 0. && hit.fraction < limit).then_some((
            hit.fraction,
            hit.point,
            hit.normal,
        ))
    }
}
