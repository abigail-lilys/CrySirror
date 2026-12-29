// SPDX-License-Identifier: MPL-2.0
//! Value queries, independent of a physics world's body handles. Player
//! 6000.7 Linux: circle 1614ac0, capsule 1616e10, segment 1624b30,
//! chain segment 1625ee0. Length scale is the standalone default of 1 m.
use super::*;
use crate::native::bind::extras::put_fields;
mod chain;
const SLOP: f32 = 0.005;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Circle,
    Capsule,
    Segment,
    Chain,
}
#[derive(Clone, Copy)]
pub(super) struct Shape {
    pub(super) a: Vec2,
    pub(super) b: Vec2,
    pub(super) r: f32,
    pub(super) kind: Kind,
}
impl Shape {
    pub(super) fn read(kind: Kind, e: &Engine, vm: &mut Runtime, v: &Value) -> R<Self> {
        let radius = |vm: &mut Runtime| f32_arg(&member(vm, v, "m_Radius")?);
        let (a, b, r) = match kind {
            Kind::Circle => {
                let c = vec_field(e, vm, v, "m_Center")?;
                (c, c, radius(vm)?)
            }
            Kind::Capsule => (
                vec_field(e, vm, v, "m_Center1")?,
                vec_field(e, vm, v, "m_Center2")?,
                radius(vm)?,
            ),
            Kind::Segment | Kind::Chain => {
                let segment;
                let s = if kind == Kind::Chain {
                    segment = member(vm, v, "m_Segment")?;
                    &segment
                } else {
                    v
                };
                (
                    vec_field(e, vm, s, "m_Point1")?,
                    vec_field(e, vm, s, "m_Point2")?,
                    0.,
                )
            }
        };
        Ok(Self { a, b, r, kind })
    }
    pub(super) fn valid(self) -> bool {
        self.a.is_finite()
            && self.b.is_finite()
            && self.r.is_finite()
            && self.r >= 0.
            && (self.kind == Kind::Circle || self.a.distance_squared(self.b) > SLOP * SLOP)
    }
    pub(super) fn axis_point(self, q: Vec2) -> Vec2 {
        let axis = self.b - self.a;
        let d = axis.length_squared();
        if d == 0. {
            return self.a;
        }
        self.a + axis * ((q - self.a).dot(axis) / d).clamp(0., 1.)
    }
    pub(super) fn closest(self, q: Vec2) -> Vec2 {
        let foot = self.axis_point(q);
        let offset = q - foot;
        if offset.length_squared() <= self.r * self.r {
            q
        } else if self.r == 0. {
            foot
        } else {
            foot + offset.normalize() * self.r
        }
    }
    // 1597a70 splits the capsule into the center rectangle and two
    // semicircles. Inertia is about the center of mass, including each
    // semicircle's offset, not the local origin.
    pub(super) fn mass(self, density: f32) -> (f32, Vec2, f32) {
        let r = self.r;
        let rr = r * r;
        let disk = if self.kind == Kind::Circle {
            density * PI * rr
        } else {
            density * (PI * r * r)
        };
        if self.kind == Kind::Circle {
            return (disk, self.a, 0.5 * disk * rr);
        }
        let length = self.a.distance(self.b);
        let rect = density * (2. * r * length);
        let half = length * 0.5;
        let inertia = rect * (length * length + 4. * rr) / 12.
            + disk * (0.5 * rr + half * half + length * (4. * r / (3. * PI)));
        (rect + disk, (self.a + self.b) * 0.5, inertia)
    }
    // Validate is a repair operation, distinct from the IsValid predicate.
    // 16179bf reconstructs a short capsule symmetrically around local zero.
    fn repaired(self) -> Self {
        let d = self.b - self.a;
        let len2 = d.length_squared();
        let (a, b) = if len2 > SLOP * SLOP {
            (self.a, self.b)
        } else {
            let u = if len2 > f32::EPSILON {
                d.normalize()
            } else {
                Vec2::Y
            };
            let v = u * (0.5 * SLOP + 0.0001);
            (v, -v)
        };
        Self {
            a,
            b,
            r: self.r.max(0.),
            ..self
        }
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, ty: &str) {
    chain::install(vm, e, ty);
    for (prefix, kind) in [
        ("Circle", Kind::Circle),
        ("Capsule", Kind::Capsule),
        ("Segment", Kind::Segment),
        ("ChainSegment", Kind::Chain),
    ] {
        let rounded = matches!(kind, Kind::Circle | Kind::Capsule);
        for (op, arity) in [
            ("IsValid", 1),
            ("Validate", 2),
            ("CalculateAABB", 3),
            ("CalculateMassConfiguration", 3),
            ("ClosestPoint", 3),
            ("OverlapPoint", 2),
            ("CastShape", 3),
            ("CastRay", if rounded { 3 } else { 4 }),
        ] {
            if op == "Validate" && kind != Kind::Capsule
                || !rounded && matches!(op, "CalculateMassConfiguration" | "OverlapPoint")
            {
                continue;
            }
            bind_static(
                vm,
                e,
                ty,
                &[&format!("{prefix}Geometry_{op}_Injected")],
                arity,
                move |e, vm, a| {
                    let s = Shape::read(kind, e, vm, &a[0])?;
                    if op == "IsValid" {
                        let ghosts = kind != Kind::Chain
                            || vec_field(e, vm, &a[0], "m_Ghost1")?.is_finite()
                                && vec_field(e, vm, &a[0], "m_Ghost2")?.is_finite();
                        return Ok(boolean(ghosts && s.valid()));
                    }
                    if op == "Validate" {
                        let s = s.repaired();
                        let first = e.layouts.new_vec2(vm, s.a)?;
                        let second = e.layouts.new_vec2(vm, s.b)?;
                        put_fields(
                            vm,
                            &a[1],
                            &[
                                ("m_Center1", first),
                                ("m_Center2", second),
                                ("m_Radius", Value::F32(s.r)),
                            ],
                        )?;
                        return Ok(None);
                    }
                    if !s.valid() {
                        return Err(host(format!("invalid {prefix}Geometry")));
                    }
                    match op {
                        "OverlapPoint" | "ClosestPoint" => {
                            let q = e.layouts.vec2(vm, &a[1])?;
                            if !q.is_finite() {
                                return Err(host("invalid geometry query point"));
                            }
                            if op == "OverlapPoint" {
                                return Ok(boolean(
                                    s.axis_point(q).distance_squared(q) <= s.r * s.r,
                                ));
                            }
                            e.layouts.put_vec2(vm, &a[2], s.closest(q))?;
                        }
                        "CastShape" => {
                            let points = [s.a, s.b];
                            super::sweep::cast_shape(
                                e,
                                vm,
                                a,
                                &points[..if kind == Kind::Circle { 1 } else { 2 }],
                                s.r,
                            )?;
                        }
                        "CastRay" => {
                            let p = vec_field(e, vm, &a[1], "m_Origin")?;
                            let d = vec_field(e, vm, &a[1], "m_Translation")?;
                            let limit = f32_arg(&member(vm, &a[1], "m_MaxFraction")?)?;
                            if !p.is_finite() || !d.is_finite() || !limit.is_finite() || limit < 0.
                            {
                                return Err(host("invalid geometry ray"));
                            }
                            let hit = s.ray(p, d, limit, !rounded && a[2].as_i32()? != 0);
                            super::sweep::Result2d::ray(hit).write(e, vm, a.last().unwrap())?;
                        }
                        "CalculateAABB" => {
                            let p = vec_field(e, vm, &a[1], "position")?;
                            let rot = member(vm, &a[1], "rotation")?;
                            let r = direction(e, vm, &rot)?;
                            if !p.is_finite() || !normalized(r) {
                                return Err(host("invalid geometry transform"));
                            }
                            let (a0, b0) = (p + r.rotate(s.a), p + r.rotate(s.b));
                            let extent = Vec2::splat(s.r);
                            let lo = e.layouts.new_vec2(vm, a0.min(b0) - extent)?;
                            let hi = e.layouts.new_vec2(vm, a0.max(b0) + extent)?;
                            put_fields(vm, &a[2], &[("m_LowerBound", lo), ("m_UpperBound", hi)])?;
                        }
                        "CalculateMassConfiguration" => {
                            let density = f32_arg(&a[1])?;
                            if !density.is_finite() || density < 0. {
                                return Err(host("invalid geometry density"));
                            }
                            let (mass, center, inertia) = s.mass(density);
                            let center = e.layouts.new_vec2(vm, center)?;
                            put_fields(
                                vm,
                                &a[2],
                                &[
                                    ("m_Center", center),
                                    ("m_Mass", Value::F32(mass)),
                                    ("m_RotationalInertia", Value::F32(inertia)),
                                ],
                            )?;
                        }
                        _ => unreachable!(),
                    }
                    Ok(None)
                },
            );
        }
    }
}

// Native player 15983e0 / 1598610 / 1598ef0. Translation is a
// displacement. Fractions are measured against it, not world distance.
type Hit = (Vec2, Vec2, f32);
impl Shape {
    pub(super) fn ray(self, p: Vec2, d: Vec2, limit: f32, one_sided: bool) -> Option<Hit> {
        let delta = self.b - self.a;
        let len = delta.length();
        let tangent = delta.normalize_or_zero();
        let n = Vec2::new(tangent.y, -tangent.x);
        let side = n.dot(p - self.a);
        let speed = d.dot(n);
        if matches!(self.kind, Kind::Segment | Kind::Chain) {
            if (one_sided && side < 0.) || speed == 0. {
                return None;
            }
            let t = -side / speed;
            if !(0.0..=limit).contains(&t) {
                return None;
            }
            let q = p + t * d;
            if !(0.0..=len).contains(&(q - self.a).dot(tangent)) {
                return None;
            }
            return Some((if side < 0. { -n } else { n }, q, t));
        }
        if self.axis_point(p).distance_squared(p) < self.r * self.r {
            return Some((Vec2::ZERO, p, 0.));
        }
        let length = d.length();
        if length == 0. {
            return None;
        }
        let unit = d / length;
        let cap = |c: Vec2| -> Option<Hit> {
            let v = c - p;
            let along = v.dot(unit);
            let offset = v - along * unit;
            let h2 = self.r * self.r - offset.length_squared();
            if h2 < 0. {
                return None;
            }
            let dist = along - h2.sqrt();
            if !(0.0..=limit * length).contains(&dist) {
                return None;
            }
            let normal = (dist * unit - v).normalize_or_zero();
            Some((normal, c + self.r * normal, dist / length))
        };
        if self.kind == Kind::Circle {
            return cap(self.a);
        }
        if speed != 0. {
            let sign = if speed < 0. { 1. } else { -1. };
            let t = (sign * self.r - side) / speed;
            if (0.0..=limit).contains(&t) {
                let q = p + t * d;
                if (0.0..=len).contains(&(q - self.a).dot(tangent)) {
                    return Some((sign * n, q, t));
                }
            }
        }
        // Only the outer half of either end circle belongs to the boundary.
        [
            cap(self.a).filter(|h| (h.1 - self.a).dot(tangent) <= 0.),
            cap(self.b).filter(|h| (h.1 - self.b).dot(tangent) >= 0.),
        ]
        .into_iter()
        .flatten()
        .min_by(|a, b| a.2.total_cmp(&b.2))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_capsule_repair_and_mass() {
        let cap = Shape {
            kind: Kind::Capsule,
            a: Vec2::ZERO,
            b: Vec2::X * SLOP,
            r: -1.,
        };
        assert!(!cap.valid());
        let fixed = cap.repaired();
        assert!(fixed.valid());
        assert_eq!(fixed.a, -fixed.b);
        assert!((fixed.a.x - 0.0026).abs() < 1e-7);
        assert_eq!(fixed.r, 0.);
        let unit = Shape {
            b: Vec2::X * 2.,
            r: 1.,
            ..cap
        };
        let (mass, center, j) = unit.mass(1.);
        assert_eq!(center, Vec2::X);
        assert!((mass - 4. - PI).abs() < 1e-6);
        assert!((j - (8. / 3. + 1.5 * PI + 8. / (3. * PI) * PI)).abs() < 1e-5);
        assert_eq!(
            unit.ray(Vec2::X, Vec2::Y, 1., false),
            Some((Vec2::ZERO, Vec2::X, 0.))
        );
        assert_eq!(
            unit.ray(Vec2::new(-3., 0.), Vec2::X * 4., 1., false),
            Some((Vec2::NEG_X, Vec2::NEG_X, 0.5))
        );
        assert_eq!(
            unit.ray(Vec2::new(1., 3.), Vec2::NEG_Y * 4., 1., false),
            Some((Vec2::Y, Vec2::ONE, 0.5))
        );
        assert_eq!(
            unit.ray(Vec2::new(1., 3.), Vec2::NEG_Y * 4., 0.49, false),
            None
        );
    }

    #[test]
    fn segment_backface_and_limit() {
        let s = Shape {
            kind: Kind::Segment,
            a: Vec2::ZERO,
            b: Vec2::X,
            r: 0.,
        };
        let p = Vec2::new(0.5, 1.);
        assert_eq!(s.ray(p, -Vec2::Y, 1., true), None);
        assert_eq!(
            s.ray(p, -Vec2::Y, 1., false),
            Some((Vec2::Y, Vec2::X * 0.5, 1.))
        );
        assert_eq!(
            s.ray(Vec2::NEG_Y, Vec2::Y, 1., true),
            Some((Vec2::NEG_Y, Vec2::ZERO, 1.))
        );
        assert_eq!(s.ray(p, Vec2::X, 1., false), None);
        assert_eq!(s.ray(p + Vec2::X, Vec2::NEG_Y, 1., false), None);
        assert_eq!(s.ray(p, Vec2::NEG_Y, 0.9, false), None);
    }
}
