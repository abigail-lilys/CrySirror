// SPDX-License-Identifier: MPL-2.0
//! ChainGeometry borrows an ordered series of points, separate from
//! PhysicsChain's world handle. Native 16261a0 checks successive pairs
//! only. CastRay (1627876) and CastShape keep the first minimum hit.
use super::super::sweep::{Motion, Result2d};
use super::*;

fn points(vm: &mut Runtime, arg: &Value) -> R<Vec<Vec2>> {
    let addr = member(vm, arg, "m_Points")?.as_native_int()? as usize;
    let n = member(vm, arg, "m_Count")?.as_i32()? as usize;
    if addr == 0 || !(3..=crate::MAX_OBJECTS).contains(&n) {
        return Ok(Vec::new());
    }
    let bytes = vm.read_native(addr, n * 8)?;
    let mut result = Vec::<Vec2>::with_capacity(n);
    for row in bytes.chunks_exact(8) {
        let v = Vec2::new(
            f32::from_le_bytes(row[..4].try_into().unwrap()),
            f32::from_le_bytes(row[4..].try_into().unwrap()),
        );
        if !v.is_finite()
            || result
                .last()
                .is_some_and(|p| p.distance_squared(v) <= SLOP * SLOP)
        {
            return Ok(Vec::new());
        }
        result.push(v);
    }
    Ok(result)
}
pub(super) fn install(vm: &mut Runtime, e: &Shared, ty: &str) {
    for (op, n) in [
        ("IsValid", 1),
        ("CalculateAABB", 3),
        ("ClosestPoint", 3),
        ("CastRay", 4),
        ("CastShape", 3),
    ] {
        bind_static(
            vm,
            e,
            ty,
            &[&format!("ChainGeometry_{op}_Injected")],
            n,
            move |e, vm, a| {
                let pts = points(vm, &a[0])?;
                if op == "IsValid" {
                    return Ok(boolean(!pts.is_empty()));
                }
                if pts.is_empty() {
                    return Err(host("invalid chain geometry"));
                }
                let edges = || {
                    pts.windows(2).map(|edge| Shape {
                        a: edge[0],
                        b: edge[1],
                        r: 0.,
                        kind: Kind::Segment,
                    })
                };
                match op {
                    "CalculateAABB" => {
                        let p = vec_field(e, vm, &a[1], "position")?;
                        let r = direction(e, vm, &member(vm, &a[1], "rotation")?)?;
                        if !p.is_finite() || !normalized(r) {
                            return Err(host("invalid chain transform"));
                        }
                        let mut lo = Vec2::splat(f32::INFINITY);
                        let mut hi = -lo;
                        for v in &pts {
                            let v = p + r.rotate(*v);
                            lo = lo.min(v);
                            hi = hi.max(v);
                        }
                        let l = e.layouts.new_vec2(vm, lo)?;
                        let h = e.layouts.new_vec2(vm, hi)?;
                        put_fields(vm, &a[2], &[("m_LowerBound", l), ("m_UpperBound", h)])?;
                    }
                    "ClosestPoint" => {
                        let q = e.layouts.vec2(vm, &a[1])?;
                        if !q.is_finite() {
                            return Err(host("invalid chain query"));
                        }
                        let mut best = pts[0];
                        for s in edges() {
                            let candidate = s.closest(q);
                            if candidate.distance_squared(q) < best.distance_squared(q) {
                                best = candidate;
                            }
                        }
                        e.layouts.put_vec2(vm, &a[2], best)?;
                    }
                    "CastRay" => {
                        let p = vec_field(e, vm, &a[1], "m_Origin")?;
                        let d = vec_field(e, vm, &a[1], "m_Translation")?;
                        let limit = f32_arg(&member(vm, &a[1], "m_MaxFraction")?)?;
                        if !p.is_finite() || !d.is_finite() || !limit.is_finite() || limit < 0. {
                            return Err(host("invalid chain ray"));
                        }
                        let sided = a[2].as_i32()? != 0;
                        let mut hit = Result2d::default();
                        for edge in edges() {
                            hit.nearer(Result2d::ray(edge.ray(p, d, limit, sided)));
                        }
                        hit.write(e, vm, &a[3])?;
                    }
                    "CastShape" => {
                        let motion = Motion::read(e, vm, &a[1], false)?;
                        let mut hit = Result2d::default();
                        for edge in pts.windows(2) {
                            hit.nearer(motion.cast(edge, 0.));
                        }
                        hit.write(e, vm, &a[2])?;
                    }
                    _ => unreachable!(),
                }
                Ok(None)
            },
        );
    }
}
