// SPDX-License-Identifier: MPL-2.0
//! The native shape pair routines operate in A's frame. Transform the
//! witnesses and direction back to world space, including a zero-fraction
//! impact. Linux 6000.7 1650f20, 1651d10, 1652570.
use super::super::polygon::Rigid;
use super::*;

fn segment(e: &Engine, vm: &mut Runtime, geom: &Value, t: &Value) -> R<(Vec2, Vec2)> {
    let t = Rigid::read(e, vm, t)?;
    let p = vec_field(e, vm, geom, "m_Point1")?;
    let q = vec_field(e, vm, geom, "m_Point2")?;
    if !p.is_finite() || !q.is_finite() {
        return Err(host("non-finite segment endpoint"));
    }
    Ok((t.apply(p, false), t.apply(q, false)))
}

// Solve the closest pair on the two supporting lines, then constrain
// the parameters to the closed segments. The parallel case starts on A.
fn closest((a, b): (Vec2, Vec2), (c, d): (Vec2, Vec2)) -> (f32, f32) {
    let (u, v, w) = (b - a, d - c, a - c);
    let (uu, vv, uv) = (u.length_squared(), v.length_squared(), u.dot(v));
    let (uw, vw) = (u.dot(w), v.dot(w));
    const EPS2: f32 = f32::EPSILON * f32::EPSILON;
    if uu < EPS2 {
        return (
            0.,
            if vv < EPS2 {
                0.
            } else {
                (vw / vv).clamp(0., 1.)
            },
        );
    }
    if vv < EPS2 {
        return ((-uw / uu).clamp(0., 1.), 0.);
    }
    let det = uu * vv - uv * uv;
    let s = if det == 0. {
        0.
    } else {
        ((uv * vw - uw * vv) / det).clamp(0., 1.)
    };
    let t = (vw + s * uv) / vv;
    if t < 0. {
        ((-uw / uu).clamp(0., 1.), 0.)
    } else if t > 1. {
        (((uv - uw) / uu).clamp(0., 1.), 1.)
    } else {
        (s, t)
    }
}
pub(in super::super) fn install(vm: &mut Runtime, e: &Shared, ty: &str) {
    bind_static(
        vm,
        e,
        ty,
        &["PhysicsQuery_SegmentDistance_Injected"],
        5,
        |e, vm, a| {
            let ab = segment(e, vm, &a[0], &a[1])?;
            let cd = segment(e, vm, &a[2], &a[3])?;
            let (s, t) = closest(ab, cd);
            let p = ab.0 + s * (ab.1 - ab.0);
            let q = cd.0 + t * (cd.1 - cd.0);
            let first = e.layouts.new_vec2(vm, p)?;
            let second = e.layouts.new_vec2(vm, q)?;
            let dist = if e.since(6000, 7) {
                ("m_SqrDistance", Value::F32(p.distance_squared(q)))
            } else {
                ("m_Distance", Value::F32(p.distance(q)))
            };
            put_fields(
                vm,
                &a[4],
                &[
                    ("m_Closest1", first),
                    ("m_Closest2", second),
                    ("m_Fraction1", Value::F32(s)),
                    ("m_Fraction2", Value::F32(t)),
                    dist,
                ],
            )?;
            Ok(None)
        },
    );
    for cast in [true, false] {
        let method = if cast {
            "PhysicsQuery_CastShapes_Injected"
        } else {
            "PhysicsQuery_ShapeDistance_Injected"
        };
        bind_static(vm, e, ty, &[method], 2, move |e, vm, a| {
            let v = &a[0];
            let (pts, n, r) = proxy_points(e, vm, &member(vm, v, "m_ShapeProxyA")?)?;
            let (mut other, len, radius) = proxy_points(e, vm, &member(vm, v, "m_ShapeProxyB")?)?;
            let ta = Rigid::read(e, vm, &member(vm, v, "m_TransformA")?)?;
            let tb = Rigid::read(e, vm, &member(vm, v, "m_TransformB")?)?;
            let local = inverse(ta.r);
            let relative = Rigid {
                p: local.rotate(tb.p - ta.p),
                r: local.rotate(tb.r),
            };
            for p in &mut other[..len] {
                *p = relative.apply(*p, false);
            }
            if cast {
                let translation = local.rotate(vec_field(e, vm, v, "m_TranslationB")?);
                let limit = f32_arg(&member(vm, v, "m_MaxFraction")?)?;
                if !translation.is_finite() || !limit.is_finite() || limit < 0. {
                    return Err(host("invalid pair motion"));
                }
                let encroach = member(vm, v, "m_CanEncroach")?.as_i32()? != 0;
                let mut hit = Motion {
                    vertices: other,
                    len,
                    radius,
                    translation,
                    limit,
                    encroach,
                }
                .cast(&pts[..n], r);
                hit.point = ta.apply(hit.point, false);
                hit.normal = ta.r.rotate(hit.normal);
                hit.write(e, vm, &a[1])?;
            } else {
                let mut cache = Simplex::default();
                let mut pair = cache.distance(&pts[..n], &other[..len], Vec2::ZERO);
                let mut gap = pair.gap().length();
                let normal = pair.gap().normalize_or_zero();
                if member(vm, v, "m_UseRadii")?.as_i32()? != 0 {
                    gap = (gap - r - radius).max(0.);
                    pair.a += normal * r;
                    pair.b -= normal * radius;
                }
                let a0 = e.layouts.new_vec2(vm, ta.apply(pair.a, false))?;
                let b0 = e.layouts.new_vec2(vm, ta.apply(pair.b, false))?;
                let dir = e.layouts.new_vec2(vm, ta.r.rotate(normal))?;
                // 15789c7: simplexCount counts exported debug snapshots. This
                // entry point supplies no trace buffer, even when GJK has vertices.
                put_fields(
                    vm,
                    &a[1],
                    &[
                        ("m_PointA", a0),
                        ("m_PointB", b0),
                        ("m_Normal", dir),
                        ("m_Distance", Value::F32(gap)),
                        ("m_Iterations", Value::I32(cache.iterations)),
                        ("m_SimplexCount", Value::I32(0)),
                    ],
                )?;
            }
            Ok(None)
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn crossing_parallel_and_degenerate_segments() {
        let ab = (Vec2::ZERO, Vec2::X);
        assert_eq!(
            closest(ab, (Vec2::new(0.5, -1.), Vec2::new(0.5, 1.))),
            (0.5, 0.5)
        );
        assert_eq!(closest(ab, (Vec2::Y, Vec2::ONE)), (0., 0.));
        assert_eq!(closest(ab, (Vec2::X * 3., Vec2::X * 2.)), (1., 1.));
        assert_eq!(closest(ab, (Vec2::ONE, Vec2::ONE)), (1., 0.));
        assert_eq!(
            closest((Vec2::ZERO, Vec2::ZERO), (Vec2::ONE, Vec2::ONE)),
            (0., 0.)
        );
    }
}
