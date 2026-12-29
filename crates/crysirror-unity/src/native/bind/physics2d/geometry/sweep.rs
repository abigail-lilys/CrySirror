// SPDX-License-Identifier: MPL-2.0
//! Convex casts in local space. Native player 6000.7 Linux 1599290,
//! 1599360, 1599420 and 15994e0 all delegate to 1578d20. The query
//! advances to a target separation between cores, with a warm simplex.
use super::*;
use crate::native::bind::extras::put_fields;
const SLOP: f32 = 0.005;
const LIMIT: i32 = 20;
pub(super) mod impact;
pub(super) mod pair;

#[derive(Clone, Copy, Default, Debug)]
pub(super) struct Result2d {
    normal: Vec2,
    point: Vec2,
    fraction: f32,
    iterations: i32,
    hit: bool,
}
impl Result2d {
    pub(super) fn world_hit(self) -> Option<(f32, Vec2, Vec2)> {
        self.hit.then_some((self.fraction, self.point, self.normal))
    }
    pub(super) fn nearer(&mut self, other: Self) -> bool {
        if other.hit && (!self.hit || other.fraction < self.fraction) {
            *self = other;
            true
        } else {
            false
        }
    }
    pub(super) fn ray(hit: Option<(Vec2, Vec2, f32)>) -> Self {
        hit.map(|(n, q, f)| Self::hit(n, q, f, 0))
            .unwrap_or_default()
    }
    fn hit(n: Vec2, q: Vec2, t: f32, i: i32) -> Self {
        Self {
            normal: n,
            point: q,
            fraction: t,
            iterations: i,
            hit: true,
        }
    }
    fn miss(iterations: i32) -> Self {
        Self {
            iterations,
            ..Self::default()
        }
    }
    pub(super) fn write(self, e: &Engine, vm: &mut Runtime, dst: &Value) -> R<()> {
        let normal = e.layouts.new_vec2(vm, self.normal)?;
        let point = e.layouts.new_vec2(vm, self.point)?;
        put_fields(
            vm,
            dst,
            &[
                ("m_Normal", normal),
                ("m_Point", point),
                ("m_Fraction", Value::F32(self.fraction)),
                ("m_Iterations", Value::I32(self.iterations)),
                (
                    if e.since(6000, 5) {
                        "m_IsValid"
                    } else {
                        "m_Hit"
                    },
                    Value::I32(self.hit as i32),
                ),
            ],
        )
    }
}
#[derive(Clone, Copy, Default)]
struct Vertex {
    indices: (usize, usize),
    a: Vec2,
    b: Vec2,
}
impl Vertex {
    fn delta(self) -> Vec2 {
        self.b - self.a
    }
}
#[derive(Default)]
struct Simplex {
    iterations: i32,
    v: [Vertex; 3],
    len: usize,
}
#[derive(Clone, Copy)]
struct Witness {
    a: Vec2,
    b: Vec2,
}
impl Witness {
    fn gap(self) -> Vec2 {
        self.b - self.a
    }
}

fn extreme(v: &[Vec2], d: Vec2) -> usize {
    let mut best = 0;
    for i in 1..v.len() {
        if d.dot(v[i]) > d.dot(v[best]) {
            best = i;
        }
    }
    best
}
impl Simplex {
    fn reduce(&mut self) -> Witness {
        let [u, v, w] = self.v;
        if self.len == 1 {
            return Witness { a: u.a, b: u.b };
        }
        if self.len == 3 {
            let (a, b, c) = (u.delta(), v.delta(), w.delta());
            let x = b.perp_dot(c);
            let y = c.perp_dot(a);
            let z = a.perp_dot(b);
            let det = x + y + z;
            if det != 0. && x * det >= 0. && y * det >= 0. && z * det >= 0. {
                let p = (x * u.a + y * v.a + z * w.a) / det;
                return Witness { a: p, b: p };
            }
        }
        let mut best = f32::INFINITY;
        let mut edge = (u, v, 0.);
        for &(i, j) in &[(0, 1), (0, 2), (1, 2)][..if self.len == 3 { 3 } else { 1 }] {
            let a = self.v[i];
            let b = self.v[j];
            let axis = b.delta() - a.delta();
            let alpha = if axis.length_squared() == 0. {
                0.
            } else {
                (-a.delta().dot(axis) / axis.length_squared()).clamp(0., 1.)
            };
            let dist = (a.delta() + alpha * axis).length_squared();
            if dist < best {
                best = dist;
                edge = (a, b, alpha);
            }
        }
        let (u, v, t) = edge;
        if t == 0. || t == 1. {
            self.len = 1;
            self.v[0] = if t == 0. { u } else { v };
            return Witness {
                a: self.v[0].a,
                b: self.v[0].b,
            };
        }
        self.len = 2;
        self.v[0] = u;
        self.v[1] = v;
        Witness {
            a: u.a.lerp(v.a, t),
            b: u.b.lerp(v.b, t),
        }
    }

    // 1577df0. Store source indices, not translated support points, between
    // iterations of conservative advancement. Duplicate support terminates GJK.
    fn distance(&mut self, a: &[Vec2], b: &[Vec2], offset: Vec2) -> Witness {
        let support = |(i, j): (usize, usize)| Vertex {
            indices: (i, j),
            a: a[i],
            b: b[j] + offset,
        };
        self.iterations = 0;
        self.len = self.len.max(1);
        for v in &mut self.v[..self.len] {
            *v = support(v.indices);
        }
        for _ in 0..LIMIT {
            let old = self.v;
            let n = self.len;
            let witness = self.reduce();
            if self.len == 3 {
                return witness;
            }
            let d = if self.len == 1 {
                -self.v[0].delta()
            } else {
                let normal = (self.v[1].delta() - self.v[0].delta()).perp();
                if normal.dot(-self.v[0].delta()) > 0. {
                    normal
                } else {
                    -normal
                }
            };
            if d.length_squared() <= 1.17549435e-35 {
                return witness;
            }
            self.iterations += 1;
            let indices = (extreme(a, -d), extreme(b, d));
            if old[..n].iter().any(|p| p.indices == indices) {
                return witness;
            }
            self.v[self.len] = support(indices);
            self.len += 1;
        }
        self.reduce()
    }
}

#[derive(Clone, Copy)]
pub(in super::super) struct Motion {
    vertices: [Vec2; 8],
    len: usize,
    radius: f32,
    translation: Vec2,
    limit: f32,
    encroach: bool,
}
impl Motion {
    pub fn ray(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Self> {
        Self::read(e, vm, v, true)
    }
    pub fn proxy(
        e: &Engine,
        vm: &mut Runtime,
        v: &Value,
        offset: Vec2,
        translation: Vec2,
    ) -> R<Self> {
        let (mut vertices, len, radius) = proxy_points(e, vm, v)?;
        for p in &mut vertices[..len] {
            *p += offset;
        }
        if vertices[..len].iter().any(|p| !p.is_finite()) || !translation.is_finite() {
            return Err(host("non-finite world query"));
        }
        Ok(Self {
            vertices,
            len,
            radius,
            translation,
            limit: 1.,
            encroach: false,
        })
    }
    pub fn point(point: Vec2) -> R<Self> {
        if !point.is_finite() {
            return Err(host("invalid query point"));
        }
        Ok(Self::stationary([point; 8], 1, 0.))
    }
    pub(super) fn stationary(vertices: [Vec2; 8], len: usize, radius: f32) -> Self {
        Self {
            vertices,
            len,
            radius,
            translation: Vec2::ZERO,
            limit: 1.,
            encroach: false,
        }
    }
    pub fn slide(mut self, translation: Vec2) -> Self {
        self.translation = translation;
        self.encroach = true;
        self
    }
    pub(super) fn plane(self, points: &[Vec2], radius: f32) -> Option<(Vec2, Vec2, f32)> {
        let pair = Simplex::default().distance(points, &self.vertices[..self.len], Vec2::ZERO);
        let dist = pair.gap().length();
        let push = radius + self.radius - dist;
        if push < 0. || dist <= f32::EPSILON {
            return None;
        }
        let n = pair.gap() / dist;
        Some((pair.a, n, push))
    }
    pub(super) fn overlaps(self, points: &[Vec2], radius: f32) -> bool {
        // Player 6000.7 15b4a9e checks distance against 0.1 * linear slop.
        let gap = Simplex::default()
            .distance(points, &self.vertices[..self.len], Vec2::ZERO)
            .gap();
        gap.length_squared() <= (radius + self.radius + 0.1 * SLOP).powi(2)
    }
    pub(super) fn polygon_ray(self, points: &[Vec2], normals: &[Vec2], radius: f32) -> Result2d {
        if radius == 0. {
            clip(
                points,
                normals,
                self.vertices[0],
                self.translation,
                self.limit,
            )
        } else {
            self.cast(points, radius)
        }
    }
    pub(super) fn shape_ray(self, shape: super::shapes::Shape) -> Result2d {
        Result2d::ray(shape.ray(
            self.vertices[0],
            self.translation,
            self.limit,
            shape.kind == super::shapes::Kind::Chain,
        ))
    }

    pub(super) fn read(e: &Engine, vm: &mut Runtime, arg: &Value, ray: bool) -> R<Self> {
        let translation = vec_field(e, vm, arg, "m_Translation")?;
        let limit = f32_arg(&member(vm, arg, "m_MaxFraction")?)?;
        if !translation.is_finite() || !limit.is_finite() || limit < 0. {
            return Err(host("invalid cast range"));
        }
        let mut vertices = [Vec2::ZERO; 8];
        let (len, radius, encroach) = if ray {
            vertices[0] = vec_field(e, vm, arg, "m_Origin")?;
            (1, 0., false)
        } else {
            let proxy = member(vm, arg, "m_ShapeProxy")?;
            let (pts, len, r) = proxy_points(e, vm, &proxy)?;
            vertices = pts;
            (len, r, member(vm, arg, "m_CanEncroach")?.as_i32()? != 0)
        };
        if !vertices[..len].iter().all(|v| v.is_finite()) {
            return Err(host("invalid cast vertices"));
        }
        Ok(Self {
            vertices,
            len,
            radius,
            translation,
            limit,
            encroach,
        })
    }
    pub(super) fn chain_ray(self, shape: super::shapes::Shape) -> Result2d {
        Result2d::ray(shape.ray(self.vertices[0], self.translation, self.limit, true))
    }
    pub(super) fn cast(self, a: &[Vec2], r: f32) -> Result2d {
        let b = &self.vertices[..self.len];
        let mut cache = Simplex::default();
        let mut target = (r + self.radius - SLOP).max(SLOP);
        let mut fraction = 0.;
        for iteration in 1..=LIMIT {
            let pair = cache.distance(a, b, fraction * self.translation);
            let distance = pair.gap().length();
            let normal = pair.gap().normalize_or_zero();
            if distance < target + SLOP * 0.25 {
                if iteration > 1 {
                    return Result2d::hit(normal, pair.a + r * normal, fraction, iteration);
                }
                if !self.encroach || distance <= 2. * SLOP {
                    return Result2d::hit(
                        Vec2::ZERO,
                        0.5 * (pair.a + r * normal) + 0.5 * (pair.b - self.radius * normal),
                        0.,
                        iteration,
                    );
                }
                target = distance - SLOP;
            }
            let approach = normal.dot(self.translation);
            if approach >= 0. {
                return Result2d::miss(iteration);
            }
            fraction += (target - distance) / approach;
            if fraction >= self.limit {
                return Result2d::miss(iteration);
            }
        }
        Result2d::miss(LIMIT)
    }
}

pub(super) fn cast_shape(
    e: &Engine,
    vm: &mut Runtime,
    args: &[Value],
    points: &[Vec2],
    radius: f32,
) -> R<()> {
    Motion::read(e, vm, &args[1], false)?
        .cast(points, radius)
        .write(e, vm, &args[2])
}
pub(super) fn cast_polygon_ray(
    e: &Engine,
    vm: &mut Runtime,
    args: &[Value],
    points: &[Vec2],
    normals: &[Vec2],
    radius: f32,
) -> R<()> {
    let m = Motion::read(e, vm, &args[1], true)?;
    // 1599070 uses exact half-plane clipping only for sharp polygons.
    let result = m.polygon_ray(points, normals, radius);
    result.write(e, vm, &args[2])
}
fn clip(points: &[Vec2], normals: &[Vec2], p: Vec2, d: Vec2, limit: f32) -> Result2d {
    let mut normal = Vec2::ZERO;
    let (mut lo, mut hi) = (0., limit);
    for (&v, &n) in points.iter().zip(normals) {
        let signed = (v - p).dot(n);
        let velocity = d.dot(n);
        if velocity == 0. {
            if signed < 0. {
                return Result2d::miss(0);
            }
        } else if velocity < 0. && signed < lo * velocity {
            lo = signed / velocity;
            normal = n;
        } else if velocity > 0. && signed < hi * velocity {
            hi = signed / velocity;
        }
        if lo > hi {
            return Result2d::miss(0);
        }
    }
    Result2d::hit(normal, p + lo * d, lo, 0)
}

fn proxy_points(e: &Engine, vm: &mut Runtime, proxy: &Value) -> R<([Vec2; 8], usize, f32)> {
    let mut vertices = [Vec2::ZERO; 8];
    let len = member(vm, proxy, "m_Count")?.as_i32()? as usize;
    let r = f32_arg(&member(vm, proxy, "m_Radius")?)?;
    if !(1..=8).contains(&len) || r < 0. || !r.is_finite() {
        return Err(host("invalid cast shape proxy"));
    }
    let data = member(vm, proxy, "m_Vertices")?;
    for (v, key) in vertices[..len].iter_mut().zip(super::polygon::FIELDS) {
        *v = vec_field(e, vm, &data, key)?;
    }

    if vertices[..len].iter().any(|v| !v.is_finite()) {
        return Err(host("non-finite shape proxy"));
    }
    Ok((vertices, len, r))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn moving(p: Vec2, r: f32, d: Vec2) -> Motion {
        let mut vertices = [Vec2::ZERO; 8];
        vertices[0] = p;
        Motion {
            vertices,
            len: 1,
            radius: r,
            translation: d,
            limit: 1.,
            encroach: false,
        }
    }
    #[test]
    fn limits_initial_contact_and_encroachment() {
        let center = [Vec2::ZERO];
        let from = Vec2::X * 2.;
        let mut a = moving(from, 0.5, Vec2::NEG_X);
        a.limit = 2. - (1.5 - SLOP);
        let miss = a.cast(&center, 1.);
        assert!(!miss.hit);
        assert_eq!(miss.iterations, 1);
        let separating = moving(from, 0.5, Vec2::X).cast(&center, 1.);
        assert!(!separating.hit);
        let hit = moving(Vec2::X, 0.5, Vec2::NEG_X).cast(&center, 1.);
        assert!(hit.hit);
        assert_eq!(
            (hit.fraction, hit.normal, hit.point, hit.iterations),
            (0., Vec2::ZERO, 0.75 * Vec2::X, 1)
        );
        let mut inside = moving(Vec2::X, 0.5, Vec2::NEG_X);
        inside.encroach = true;
        let hit = inside.cast(&center, 1.);
        assert!(hit.hit);
        assert!((hit.fraction - SLOP).abs() < 1e-6);
        assert_eq!(hit.normal, Vec2::X);
    }
    #[test]
    fn proxy_edge_contact_and_rounded_ray() {
        let square = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y];
        let mut m = moving(Vec2::new(-3., 0.25), 0.25, 6. * Vec2::X);
        m.vertices[1] = Vec2::new(-3., 0.75);
        m.len = 2;
        let hit = m.cast(&square, 0.5);
        assert!(hit.hit && hit.normal.abs_diff_eq(Vec2::NEG_X, 0.00001));
        assert!((hit.point.x + 0.5).abs() < 1e-6);
        assert!((hit.fraction - 2.255 / 6.).abs() < 1e-6);
        let hit = moving(Vec2::splat(-2.), 0., Vec2::splat(4.)).cast(&square, 0.5);
        assert!(hit.hit);
        assert!(hit.point.abs_diff_eq(-0.5 * Vec2::ONE.normalize(), 0.00001));
        let normals = [Vec2::NEG_Y, Vec2::X, Vec2::Y, Vec2::NEG_X];
        let hit = clip(&square, &normals, Vec2::splat(0.5), Vec2::Y, 1.);
        assert!(hit.hit && hit.point == Vec2::splat(0.5) && hit.fraction == 0.);
        assert!(!clip(&square, &normals, Vec2::NEG_ONE, Vec2::Y, 1.).hit);
    }
}
