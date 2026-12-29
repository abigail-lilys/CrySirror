// SPDX-License-Identifier: MPL-2.0
//! Value operations exported by PhysicsLowLevelScripting2D (6000.3/4)
//! and Scripting2D (6000.5+). The managed structs contain nested vectors.
//! Native reference: Linux 6000.7.0f1 PhysicsCore2D registration table.
use super::super::{
    physics::{member, named},
    register,
};
use crate::native::{
    Engine, R, Shared, host,
    math::{boolean, f32_arg, put},
};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::Vec2;
use std::f32::consts::{PI, TAU};

// These are the raw, blittable signatures with explicit ref/out slots.
// Keep the managed wrapper bodies in IL, including their out locals.
fn bind_static(
    vm: &mut Runtime,
    e: &Shared,
    ty: &str,
    names: &[&str],
    arity: usize,
    f: impl Fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>> + Send + Sync + 'static,
) {
    let f = std::sync::Arc::new(f);
    for name in names {
        register(vm, e, ty, name, arity, true, f.clone());
    }
}

#[derive(Clone, Copy)]
struct Api(&'static str);

impl Api {
    fn object(
        self,
        e: &Engine,
        vm: &mut Runtime,
        short: &str,
        fields: &[(&str, Value)],
    ) -> R<Value> {
        named(e, vm, &format!("{}.{}", self.0, short), fields)
    }
    fn rotation(self, e: &Engine, vm: &mut Runtime, d: Vec2) -> R<Value> {
        let v = e.layouts.new_vec2(vm, d)?;
        self.object(e, vm, "PhysicsRotate", &[("direction", v)])
    }
}

fn vec_field(e: &Engine, vm: &mut Runtime, v: &Value, field: &str) -> R<Vec2> {
    let f = member(vm, v, field)?;
    e.layouts.vec2(vm, &f)
}
fn direction(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Vec2> {
    vec_field(e, vm, v, "direction")
}
fn inverse(r: Vec2) -> Vec2 {
    Vec2::new(r.x, -r.y)
}
fn normalized(r: Vec2) -> bool {
    let n = r.length_squared();
    n > 0.9994 && n < 1.0006
}
fn unwind(x: f32) -> f32 {
    let angle = x % TAU;
    if angle > PI {
        angle - TAU
    } else if angle < -PI {
        angle + TAU
    } else {
        angle
    }
}
mod attached;
pub(super) use attached::{ClipPoint, Collider, Patch};
pub(super) use sweep::{Motion, impact::Travel};
pub(super) fn time_of_impact(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<()> {
    sweep::impact::query(e, vm, a)
}
mod polygon;
pub(super) use polygon::{compose, partition_paths};
mod shapes;
mod sweep;

fn bounds(e: &Engine, vm: &mut Runtime, value: &Value) -> R<(Vec2, Vec2)> {
    Ok((
        vec_field(e, vm, value, "m_LowerBound")?,
        vec_field(e, vm, value, "m_UpperBound")?,
    ))
}
fn valid_point(v: Vec2) -> bool {
    // Default PhysicsGlobal length scale is one unit per metre.
    v.is_finite() && v.abs().max_element() <= 100_000.
}

fn cast(lo: Vec2, hi: Vec2, start: Vec2, delta: Vec2, max: f32) -> Option<(Vec2, Vec2, f32)> {
    let (mut near, mut far) = (f32::NEG_INFINITY, max);
    let mut normal = Vec2::ZERO;
    for axis in 0..2 {
        let speed = delta[axis];
        if speed.abs() < f32::EPSILON {
            if start[axis] < lo[axis] || start[axis] > hi[axis] {
                return None;
            }
            continue;
        }
        let a = (lo[axis] - start[axis]) / speed;
        let b = (hi[axis] - start[axis]) / speed;
        if a.min(b) > near {
            near = a.min(b);
            normal = Vec2::ZERO;
            normal[axis] = -speed.signum();
        }
        far = far.min(a.max(b));
        if near > far {
            return None;
        }
    }
    if near < 0. {
        return None;
    }
    Some((normal, start.lerp(start + delta, near), near))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(6000, 3) {
        return;
    }
    let (ns, ty) = if e.since(6000, 5) {
        ("Unity.U2D.Physics", "Unity.U2D.Physics.Scripting2D")
    } else {
        (
            "UnityEngine.LowLevelPhysics2D",
            "UnityEngine.LowLevelPhysics2D.PhysicsLowLevelScripting2D",
        )
    };
    let api = Api(ns);
    for (name, x) in [("PhysicsMath_PI", PI), ("PhysicsMath_TAU", TAU)] {
        bind_static(vm, e, ty, &[name], 0, move |_, _, _| {
            Ok(Some(Value::F32(x)))
        });
    }
    for (name, op) in [
        ("PhysicsMath_ToDegrees", f32::to_degrees as fn(f32) -> f32),
        ("PhysicsMath_ToRadians", f32::to_radians),
        ("PhysicsRotate_UnwindAngle", unwind),
    ] {
        bind_static(vm, e, ty, &[name], 1, move |_, _, a| {
            Ok(Some(Value::F32(op(f32_arg(&a[0])?))))
        });
    }
    bind_static(vm, e, ty, &["PhysicsMath_Atan2"], 2, |_, _, a| {
        let (y, x) = (f32_arg(&a[0])?, f32_arg(&a[1])?);
        Ok(Some(Value::F32(if y == 0. && x == 0. {
            0.
        } else {
            y.atan2(x)
        })))
    });
    bind_static(vm, e, ty, &["PhysicsMath_CosSin"], 3, |_, vm, a| {
        let (s, c) = f32_arg(&a[0])?.sin_cos();
        put(vm, &a[1], Value::F32(c))?;
        put(vm, &a[2], Value::F32(s))?;
        Ok(None)
    });
    bind_static(vm, e, ty, &["PhysicsMath_SpringDamper"], 5, |_, _, a| {
        let omega = TAU * f32_arg(&a[0])?;
        let damping = f32_arg(&a[1])?;
        let (x, v, h) = (f32_arg(&a[2])?, f32_arg(&a[3])?, f32_arg(&a[4])?);
        let stiffness = omega * omega;
        let updated = (v - h * stiffness * x) / (1. + h * (2. * damping * omega + h * stiffness));
        Ok(Some(Value::F32(updated)))
    });
    bind_static(
        vm,
        e,
        ty,
        &["PhysicsPlane_IsValid_Injected"],
        1,
        |e, vm, a| {
            let normal = vec_field(e, vm, &a[0], "normal")?;
            let offset = f32_arg(&member(vm, &a[0], "offset")?)?;
            Ok(boolean(
                (normal.length_squared() - 1.).abs() < 100. * f32::EPSILON && offset.is_finite(),
            ))
        },
    );
    bind_static(
        vm,
        e,
        ty,
        &["PhysicsPlane_GetSeparation_Injected"],
        2,
        |e, vm, a| {
            let n = vec_field(e, vm, &a[0], "normal")?;
            let offset = f32_arg(&member(vm, &a[0], "offset")?)?;
            Ok(Some(Value::F32(n.dot(e.layouts.vec2(vm, &a[1])?) - offset)))
        },
    );
    rotations(vm, e, ty, api);
    shapes::install(vm, e, ty);
    sweep::pair::install(vm, e, ty);
    polygon::install(vm, e, ty, api);
    boxes(vm, e, ty, api);
    transforms(vm, e, ty, api);
}

fn rotations(vm: &mut Runtime, e: &Shared, ty: &str, api: Api) {
    bind_static(
        vm,
        e,
        ty,
        &[
            "PhysicsRotate_IsValid_Injected",
            "PhysicsRotate_IsNormalized_Injected",
        ],
        1,
        |e, vm, a| Ok(boolean(normalized(direction(e, vm, &a[0])?))),
    );
    bind_static(
        vm,
        e,
        ty,
        &["PhysicsRotate_GetAngle_Injected"],
        1,
        |e, vm, a| {
            let d = direction(e, vm, &a[0])?;
            Ok(Some(Value::F32(d.y.atan2(d.x))))
        },
    );
    bind_static(
        vm,
        e,
        ty,
        &["PhysicsRotate_GetRelativeAngle_Injected"],
        2,
        |e, vm, a| {
            let r = direction(e, vm, &a[0])?;
            let s = direction(e, vm, &a[1])?;
            Ok(Some(Value::F32(r.perp_dot(s).atan2(r.dot(s)))))
        },
    );
    bind_static(
        vm,
        e,
        ty,
        &["PhysicsRotate_AngularVelocity_Injected"],
        3,
        |e, vm, a| {
            let r = direction(e, vm, &a[0])?;
            let s = direction(e, vm, &a[1])?;
            let dt = f32_arg(&a[2])?;
            if dt <= 0. {
                return Err(host("rotation delta time must be positive"));
            }
            Ok(Some(Value::F32(r.perp_dot(s) / dt)))
        },
    );
    for (name, n) in [
        ("CreateAngle", 2),
        ("Normalize", 2),
        ("IntegrateRotation", 3),
        ("LerpRotation", 4),
        ("MultiplyRotation", 3),
        ("InverseMultiplyRotation", 3),
        ("Rotate", 3),
    ] {
        bind_static(
            vm,
            e,
            ty,
            &[&format!("PhysicsRotate_{name}_Injected")],
            n,
            move |e, vm, a| {
                let out = match name {
                    "CreateAngle" => Vec2::from_angle(f32_arg(&a[0])?),
                    "Normalize" => e.layouts.vec2(vm, &a[0])?.normalize_or_zero(),
                    _ => {
                        let r = direction(e, vm, &a[0])?;
                        match name {
                            "IntegrateRotation" => {
                                (r + r.perp() * f32_arg(&a[1])?).normalize_or_zero()
                            }
                            "Rotate" => r.rotate(Vec2::from_angle(f32_arg(&a[1])?)),
                            "LerpRotation" => r
                                .lerp(direction(e, vm, &a[1])?, f32_arg(&a[2])?)
                                .normalize_or_zero(),
                            "MultiplyRotation" => r.rotate(direction(e, vm, &a[1])?),
                            "InverseMultiplyRotation" => {
                                inverse(r).rotate(direction(e, vm, &a[1])?)
                            }
                            _ => unreachable!(),
                        }
                    }
                };
                let v = api.rotation(e, vm, out)?;
                put(vm, &a[n - 1], v)?;
                Ok(None)
            },
        );
    }
    for (name, inv) in [("RotateVector", false), ("InverseRotateVector", true)] {
        bind_static(
            vm,
            e,
            ty,
            &[&format!("PhysicsRotate_{name}_Injected")],
            3,
            move |e, vm, a| {
                let r = direction(e, vm, &a[0])?;
                let v = e.layouts.vec2(vm, &a[1])?;
                let result = if inv { inverse(r) } else { r }.rotate(v);
                e.layouts.put_vec2(vm, &a[2], result)?;
                Ok(None)
            },
        );
    }
}

fn boxes(vm: &mut Runtime, e: &Shared, ty: &str, api: Api) {
    for (name, n) in [
        ("IsValid", 1),
        ("Perimeter", 1),
        ("OverlapPoint", 2),
        ("Contains", 2),
        ("Overlap", 2),
        ("Center", 2),
        ("Extents", 2),
        ("Union", 3),
        ("CastRay", 3),
    ] {
        bind_static(
            vm,
            e,
            ty,
            &[&format!("PhysicsAABB_{name}_Injected")],
            n,
            move |e, vm, a| {
                let (lo, hi) = bounds(e, vm, &a[0])?;
                match name {
                    "IsValid" => {
                        return Ok(boolean(
                            valid_point(lo) && valid_point(hi) && lo.cmple(hi).all(),
                        ));
                    }
                    "Perimeter" => return Ok(Some(Value::F32(2. * (hi - lo).element_sum()))),
                    "OverlapPoint" => {
                        let p = e.layouts.vec2(vm, &a[1])?;
                        return Ok(boolean(lo.cmple(p).all() && p.cmple(hi).all()));
                    }
                    "Center" | "Extents" => {
                        let v = if name == "Center" { hi + lo } else { hi - lo };
                        e.layouts.put_vec2(vm, &a[1], 0.5 * v)?;
                    }
                    "CastRay" => {
                        let p = vec_field(e, vm, &a[1], "m_Origin")?;
                        let d = vec_field(e, vm, &a[1], "m_Translation")?;
                        let limit = f32_arg(&member(vm, &a[1], "m_MaxFraction")?)?;
                        let hit = cast(lo, hi, p, d, limit);
                        let (normal, point, fraction) = hit.unwrap_or_default();
                        let normal = e.layouts.new_vec2(vm, normal)?;
                        let point = e.layouts.new_vec2(vm, point)?;
                        let result = api.object(
                            e,
                            vm,
                            "PhysicsQuery+CastResult",
                            &[
                                ("m_Normal", normal),
                                ("m_Point", point),
                                ("m_Fraction", Value::F32(fraction)),
                                ("m_Iterations", Value::I32(0)),
                                (
                                    if e.since(6000, 5) {
                                        "m_IsValid"
                                    } else {
                                        "m_Hit"
                                    },
                                    Value::I32(hit.is_some() as i32),
                                ),
                            ],
                        )?;
                        put(vm, &a[2], result)?;
                    }
                    "Contains" | "Overlap" | "Union" => {
                        let (l, r) = bounds(e, vm, &a[1])?;
                        if name == "Contains" {
                            return Ok(boolean(lo.cmple(l).all() && r.cmple(hi).all()));
                        }
                        if name == "Overlap" {
                            return Ok(boolean(lo.cmple(r).all() && l.cmple(hi).all()));
                        }
                        let lower = e.layouts.new_vec2(vm, lo.min(l))?;
                        let upper = e.layouts.new_vec2(vm, hi.max(r))?;
                        let v = api.object(
                            e,
                            vm,
                            "PhysicsAABB",
                            &[("m_LowerBound", lower), ("m_UpperBound", upper)],
                        )?;
                        put(vm, &a[2], v)?;
                    }
                    _ => unreachable!(),
                }
                Ok(None)
            },
        );
    }
}

fn transforms(vm: &mut Runtime, e: &Shared, ty: &str, api: Api) {
    for (name, n) in [
        ("IsValid", 1),
        ("TransformPoint", 3),
        ("InverseTransformPoint", 3),
        ("MultiplyTransform", 3),
        ("InverseMultiplyTransform", 3),
    ] {
        bind_static(
            vm,
            e,
            ty,
            &[&format!("PhysicsTransform_{name}_Injected")],
            n,
            move |e, vm, a| {
                let p = vec_field(e, vm, &a[0], "position")?;
                let rot = member(vm, &a[0], "rotation")?;
                let r = direction(e, vm, &rot)?;
                if name == "IsValid" {
                    return Ok(boolean(p.is_finite() && normalized(r)));
                }
                let inv = name.starts_with("Inverse");
                let point = |q: Vec2| {
                    if inv {
                        inverse(r).rotate(q - p)
                    } else {
                        p + r.rotate(q)
                    }
                };
                if name.ends_with("Point") {
                    let q = e.layouts.vec2(vm, &a[1])?;
                    e.layouts.put_vec2(vm, &a[2], point(q))?;
                } else {
                    let q = vec_field(e, vm, &a[1], "position")?;
                    let other = member(vm, &a[1], "rotation")?;
                    let s = direction(e, vm, &other)?;
                    let pos = e.layouts.new_vec2(vm, point(q))?;
                    let rotation =
                        api.rotation(e, vm, if inv { inverse(r) } else { r }.rotate(s))?;
                    let v = api.object(
                        e,
                        vm,
                        "PhysicsTransform",
                        &[("position", pos), ("rotation", rotation)],
                    )?;
                    put(vm, &a[2], v)?;
                }
                Ok(None)
            },
        );
    }
}

#[cfg(test)]
mod tests;
