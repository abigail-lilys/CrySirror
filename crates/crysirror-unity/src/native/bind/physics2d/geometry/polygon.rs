// SPDX-License-Identifier: MPL-2.0
//! Convex value geometry. Unity 6000.7 Linux 1619500 passes half sizes
//! to 15978f0. Inscribing reduces both half extents before rotation.
use super::*;
use crate::native::bind::extras::put_fields;

mod hull;
mod span;
pub(in crate::native::bind::physics2d) use span::{compose, partition_paths};
const N: usize = 8;
pub(super) const FIELDS: [&str; N] = [
    "m_Vertex0",
    "m_Vertex1",
    "m_Vertex2",
    "m_Vertex3",
    "m_Vertex4",
    "m_Vertex5",
    "m_Vertex6",
    "m_Vertex7",
];
#[derive(Clone, Copy)]
pub(super) struct Rigid {
    pub(super) p: Vec2,
    pub(super) r: Vec2,
}
impl Rigid {
    pub(super) fn read(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Self> {
        let p = vec_field(e, vm, v, "position")?;
        let r = direction(e, vm, &member(vm, v, "rotation")?)?;
        if !p.is_finite() || !normalized(r) {
            return Err(host("invalid physics transform"));
        }
        Ok(Self { p, r })
    }
    pub(super) fn apply(self, q: Vec2, inv: bool) -> Vec2 {
        if inv {
            inverse(self.r).rotate(q - self.p)
        } else {
            self.r.rotate(q) + self.p
        }
    }
}
#[derive(Clone, Copy, Default)]
pub(super) struct Polygon {
    pub(super) v: [Vec2; N],
    pub(super) n: [Vec2; N],
    pub(super) count: usize,
    pub(super) c: Vec2,
    pub(super) radius: f32,
}
impl Polygon {
    fn rectangle(size: Vec2, radius: f32, inscribe: bool) -> R<Self> {
        let h = size * 0.5 - Vec2::splat(if inscribe { radius } else { 0. });
        if !h.is_finite() || h.min_element() <= 0. || !radius.is_finite() || radius < 0. {
            return Err(host("invalid polygon box size or radius"));
        }
        let mut out = Self {
            count: 4,
            radius,
            ..Default::default()
        };
        out.v[..4].copy_from_slice(&[-h, Vec2::new(h.x, -h.y), h, Vec2::new(-h.x, h.y)]);
        out.n[..4].copy_from_slice(&[Vec2::NEG_Y, Vec2::X, Vec2::Y, Vec2::NEG_X]);
        Ok(out)
    }
    pub(super) fn transform(mut self, t: Rigid, inv: bool) -> Self {
        let rot = if inv { inverse(t.r) } else { t.r };
        for i in 0..self.count {
            self.v[i] = t.apply(self.v[i], inv);
            self.n[i] = rot.rotate(self.n[i]);
        }
        self.c = t.apply(self.c, inv);
        self
    }
    pub(super) fn edges(&self) -> impl Iterator<Item = (Vec2, Vec2)> + '_ {
        (0..self.count).map(|i| (self.v[i], self.v[(i + 1) % self.count]))
    }
    pub(super) fn bounds(&self, t: Rigid) -> (Vec2, Vec2) {
        let p = t.apply(self.v[0], false);
        let (lo, hi) = self.v[1..self.count]
            .iter()
            .map(|&v| t.apply(v, false))
            .fold((p, p), |(a, b), v| (a.min(v), b.max(v)));
        let r = Vec2::splat(self.radius);
        (lo - r, hi + r)
    }
    // Distance to the convex core, with the query itself as witness inside.
    // Native OverlapPoint compares this distance against the rounding radius.
    pub(super) fn project(&self, p: Vec2) -> (Vec2, f32) {
        let mut best = (Vec2::ZERO, f32::INFINITY);
        let mut pos = false;
        let mut neg = false;
        for (a, b) in self.edges() {
            let edge = b - a;
            let rel = p - a;
            let cross = edge.perp_dot(rel);
            pos |= cross > 0.;
            neg |= cross < 0.;
            let q = a + edge * (rel.dot(edge) / edge.length_squared()).clamp(0., 1.);
            let d = q.distance_squared(p);
            if d < best.1 {
                best = (q, d);
            }
        }
        if pos && neg {
            (best.0, best.1.sqrt())
        } else {
            (p, 0.)
        }
    }
    // 1597b90 expands vertices along the normalized corner bisectors by
    // 1.412*r before triangulating. Use a local origin so translating a
    // small polygon far from zero does not blow up its central moment.
    pub(super) fn mass(&self, density: f32) -> (f32, Vec2, f32) {
        let mut corners = self.v;
        if self.radius > 0. {
            for (i, v) in corners[..self.count].iter_mut().enumerate() {
                let n = self.n[(i + self.count - 1) % self.count] + self.n[i];
                *v += n.normalize_or_zero() * (1.412 * self.radius);
            }
        }
        let base = corners[0];
        let mut area = 0.;
        let mut first = Vec2::ZERO;
        let mut second = 0.;
        for e in corners[1..self.count].windows(2) {
            let (a, b) = (e[0] - base, e[1] - base);
            let tri = a.perp_dot(b) * 0.5;
            area += tri;
            first += tri / 3. * (a + b);
            second += tri / 6. * (a.length_squared() + a.dot(b) + b.length_squared());
        }
        let center = first / area;
        let mass = density * area;
        (
            mass,
            base + center,
            density * second - mass * center.length_squared(),
        )
    }
    pub(super) fn read(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Self> {
        let count = member(vm, v, "m_Count")?.as_i32()? as usize;
        let c = vec_field(e, vm, v, "m_Centroid")?;
        let radius = f32_arg(&member(vm, v, "m_Radius")?)?;
        if !(3..=N).contains(&count) || !c.is_finite() || !radius.is_finite() || radius < 0. {
            return Ok(Self::default());
        }
        let mut p = Self {
            c,
            count,
            radius,
            ..Default::default()
        };
        for (name, items) in [("vertices", &mut p.v), ("normals", &mut p.n)] {
            let a = member(vm, v, name)?;
            for i in 0..count {
                items[i] = vec_field(e, vm, &a, FIELDS[i])?;
                if !items[i].is_finite() {
                    return Ok(Self::default());
                }
            }
        }
        Ok(p)
    }
    fn write(&self, api: Api, e: &Engine, vm: &mut Runtime, out: &Value) -> R<()> {
        let mut array = |data: &[Vec2; N]| -> R<Value> {
            let mut f = Vec::with_capacity(N);
            for (name, &v) in FIELDS.into_iter().zip(data) {
                f.push((name, e.layouts.new_vec2(vm, v)?));
            }
            api.object(e, vm, "PhysicsShape+ShapeArray", &f)
        };
        let vertices = array(&self.v)?;
        let normals = array(&self.n)?;
        let c = e.layouts.new_vec2(vm, self.c)?;
        put_fields(
            vm,
            out,
            &[
                ("vertices", vertices),
                ("normals", normals),
                ("m_Centroid", c),
                ("m_Radius", Value::F32(self.radius)),
                ("m_Count", Value::I32(self.count as i32)),
            ],
        )
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, ty: &str, api: Api) {
    span::install(vm, e, ty, api);
    bind_static(
        vm,
        e,
        ty,
        &["PolygonGeometry_IsValid_Injected"],
        1,
        |e, vm, a| Ok(boolean(Polygon::read(e, vm, &a[0])?.valid())),
    );
    bind_static(
        vm,
        e,
        ty,
        &["PolygonGeometry_Validate_Injected"],
        2,
        move |e, vm, a| {
            let p = Polygon::read(e, vm, &a[0])?;
            Polygon::hull(&p.v[..p.count], p.radius).write(api, e, vm, &a[1])?;
            Ok(None)
        },
    );
    bind_static(
        vm,
        e,
        ty,
        &["PolygonGeometry_CreateBox_Injected"],
        5,
        move |e, vm, a| {
            let p = Polygon::rectangle(
                e.layouts.vec2(vm, &a[0])?,
                f32_arg(&a[1])?,
                a[3].as_i32()? != 0,
            )?;
            p.transform(Rigid::read(e, vm, &a[2])?, false)
                .write(api, e, vm, &a[4])?;
            Ok(None)
        },
    );
    for (op, arity) in [
        ("CastShape", 3),
        ("CastRay", 3),
        ("CalculateAABB", 3),
        ("CalculateMassConfiguration", 3),
        ("ClosestPoint", 3),
        ("OverlapPoint", 2),
        ("Transform_WithPhysicsTransform", 3),
        ("InverseTransform_WithPhysicsTransform", 3),
    ] {
        bind_static(
            vm,
            e,
            ty,
            &[&format!("PolygonGeometry_{op}_Injected")],
            arity,
            move |e, vm, a| {
                let p = Polygon::read(e, vm, &a[0])?;
                if p.count == 0 {
                    return Err(host("invalid polygon geometry"));
                }
                match op {
                    "CastShape" => super::sweep::cast_shape(e, vm, a, &p.v[..p.count], p.radius)?,
                    "CastRay" => super::sweep::cast_polygon_ray(
                        e,
                        vm,
                        a,
                        &p.v[..p.count],
                        &p.n[..p.count],
                        p.radius,
                    )?,
                    "ClosestPoint" | "OverlapPoint" => {
                        let q = e.layouts.vec2(vm, &a[1])?;
                        if !q.is_finite() {
                            return Err(host("invalid polygon query point"));
                        }
                        let (w, d) = p.project(q);
                        if op == "OverlapPoint" {
                            return Ok(boolean(d <= p.radius));
                        }
                        let closest = if d <= p.radius {
                            q
                        } else {
                            w + (q - w) * (p.radius / d)
                        };
                        e.layouts.put_vec2(vm, &a[2], closest)?;
                    }
                    "CalculateAABB" => {
                        let (lo, hi) = p.bounds(Rigid::read(e, vm, &a[1])?);
                        let lo = e.layouts.new_vec2(vm, lo)?;
                        let hi = e.layouts.new_vec2(vm, hi)?;
                        put_fields(vm, &a[2], &[("m_LowerBound", lo), ("m_UpperBound", hi)])?;
                    }
                    "CalculateMassConfiguration" => {
                        let density = f32_arg(&a[1])?;
                        if !density.is_finite() || density < 0. {
                            return Err(host("invalid polygon density"));
                        }
                        let (mass, c, j) = p.mass(density);
                        let c = e.layouts.new_vec2(vm, c)?;
                        put_fields(
                            vm,
                            &a[2],
                            &[
                                ("m_Center", c),
                                ("m_Mass", Value::F32(mass)),
                                ("m_RotationalInertia", Value::F32(j)),
                            ],
                        )?;
                    }
                    "Transform_WithPhysicsTransform" | "InverseTransform_WithPhysicsTransform" => {
                        p.transform(Rigid::read(e, vm, &a[1])?, op.starts_with("Inverse"))
                            .write(api, e, vm, &a[2])?;
                    }
                    _ => unreachable!(),
                }
                Ok(None)
            },
        );
    }
}
