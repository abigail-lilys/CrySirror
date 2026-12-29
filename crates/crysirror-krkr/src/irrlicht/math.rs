// SPDX-License-Identifier: MPL-2.0
//! Binding conventions from drawdeviceIrrlicht/Main.cpp (dec49af9).
//! Script vectors are mutable. Interpolation follows Irrlicht's ordering.
use super::*;
use V::{Integer as I, Object as O, Real as F};
use glam::{EulerRot, Mat4, Quat, Vec3, Vec4};
fn num(a: &[V], i: usize) -> Result<f32> {
    Ok(a.get(i).ok_or_else(TjsError::bad_param_count)?.to_real()? as f32)
}
fn v(rt: &Rt, h: H) -> Result<Vec3> {
    Ok(Vec3::from(animator::read(rt, h)?))
}
fn assign(rt: &mut Rt, h: H, p: Vec3) {
    for (k, n) in ["x", "y", "z"].into_iter().zip(p.to_array()) {
        if k != "z" || rt.has_object_member(h, "z") {
            rt.set_object_member(h, k, F(n as f64));
        }
    }
}
fn vec_obj(rt: &mut Rt, p: Vec3) -> Result<V> {
    Ok(O(value(
        rt,
        "vector3df",
        &p.to_array().map(|x| F(x as f64)),
    )?))
}
pub(super) fn vector_members(rt: &mut Rt, h: H, kind: &str) {
    let two = kind == "vector2df";
    rt.register_object_native_property(
        h,
        "length",
        move |rt, _| Ok(F(v(rt, h)?.length() as f64)),
        move |rt, _, n| {
            let p = v(rt, h)?.normalize_or_zero() * n.to_real()? as f32;
            assign(rt, h, p);
            Ok(())
        },
    );
    for name in ["lengthSQ", "horizontalAngle", "angle", "angleTrig"] {
        if (two && name == "horizontalAngle") || (!two && name.starts_with("angle")) {
            continue;
        }
        rt.register_object_native_property(
            h,
            name,
            move |rt, _| {
                let p = v(rt, h)?;
                match name {
                    "lengthSQ" => Ok(F(p.length_squared().into())),
                    "horizontalAngle" => vec_obj(
                        rt,
                        Vec3::new(
                            (-p.y).atan2(p.x.hypot(p.z)).to_degrees().rem_euclid(360.),
                            p.x.atan2(p.z).to_degrees().rem_euclid(360.),
                            0.,
                        ),
                    ),
                    _ => Ok(F((if name == "angle" { -p.y } else { p.y })
                        .atan2(p.x)
                        .to_degrees()
                        .rem_euclid(360.)
                        .into())),
                }
            },
            read_only,
        );
    }
    for name in [
        "dotProduct",
        "crossProduct",
        "equals",
        "getDistanceFrom",
        "getDistanceFromSQ",
        "normalize",
        "invert",
        "getAngleWith",
        "getInterpolated",
        "getInterpolated_quadratic",
        "interpolate",
        "isBetweenPoints",
        "rotateXYBy",
        "rotateXZBy",
        "rotateYZBy",
    ] {
        rt.register_object_native(h, name, move |rt: &mut Rt, _, a: Vec<V>| {
            let x = v(rt, h)?;
            let at = |i| v(rt, obj(&a, i)?);
            let p = match name {
                "dotProduct" => return Ok(F(x.dot(at(0)?).into())),
                "crossProduct" => return vec_obj(rt, x.cross(at(0)?)),
                "equals" => {
                    return Ok(I(x
                        .abs_diff_eq(at(0)?, if a.len() > 1 { num(&a, 1)? } else { 1e-6 })
                        .into()));
                }
                "getDistanceFrom" => return Ok(F(x.distance(at(0)?).into())),
                "getDistanceFromSQ" => return Ok(F(x.distance_squared(at(0)?).into())),
                "normalize" => x.normalize_or_zero(),
                "invert" => -x,
                "getAngleWith" => {
                    return Ok(F(x
                        .normalize_or_zero()
                        .dot(at(0)?.normalize_or_zero())
                        .abs()
                        .clamp(0., 1.)
                        .acos()
                        .to_degrees()
                        .into()));
                }
                "getInterpolated" => at(0)?.lerp(x, num(&a, 1)?),
                "getInterpolated_quadratic" => {
                    let t = num(&a, 2)?;
                    x.lerp(at(0)?, t).lerp(at(0)?.lerp(at(1)?, t), t)
                }
                "interpolate" => at(1)?.lerp(at(0)?, num(&a, 2)?),
                "isBetweenPoints" => {
                    let (l, r) = (at(0)?, at(1)?);
                    let d = l.distance_squared(r);
                    return Ok(I((x.distance_squared(l) <= d
                        && x.distance_squared(r) <= d)
                        .into()));
                }
                _ => {
                    let center = if a.len() > 1 { at(1)? } else { Vec3::ZERO };
                    let angle = num(&a, 0)?.to_radians();
                    let rot = match name {
                        "rotateXYBy" => Quat::from_rotation_z(angle),
                        "rotateXZBy" => Quat::from_rotation_y(-angle),
                        _ => Quat::from_rotation_x(angle),
                    };
                    center + rot * (x - center)
                }
            };
            if name.starts_with("getInterpolated") {
                if two {
                    return Ok(O(value(rt, "vector2df", &[F(p.x.into()), F(p.y.into())])?));
                }
                return vec_obj(rt, p);
            }
            assign(rt, h, p);
            Ok(O(h))
        });
    }
}
pub(super) fn edges(rt: &Rt, h: H) -> Result<(Vec3, Vec3)> {
    Ok((
        v(rt, field(rt, h, "minEdge")?)?,
        v(rt, field(rt, h, "maxEdge")?)?,
    ))
}
fn set_box(rt: &mut Rt, h: H, min: Vec3, max: Vec3) -> Result<()> {
    for (key, p) in [("minEdge", min), ("maxEdge", max)] {
        let val = vec_obj(rt, p)?;
        rt.set_object_member(h, key, val);
    }
    Ok(())
}
pub(super) fn bounds(rt: &mut Rt, min: Vec3, max: Vec3) -> Result<V> {
    let h = rt.alloc_ordinary_object();
    rt.add_object_class_info(h, "aabbox3df");
    set_box(rt, h, min, max)?;
    for key in [
        "addInternalBox",
        "getCenter",
        "getExtent",
        "getInterpolated",
        "intersectsWithBox",
        "isEmpty",
        "isFullInside",
        "isPointInside",
        "isPointTotalInside",
        "repair",
    ] {
        rt.register_object_native(h, key, move |rt: &mut Rt, _, a: Vec<V>| {
            let (x, y) = edges(rt, h)?;
            match key {
                "getCenter" => vec_obj(rt, (x + y) * 0.5),
                "getExtent" => vec_obj(rt, y - x),
                "isEmpty" => Ok(I(x.abs_diff_eq(y, 1e-6).into())),
                "repair" => {
                    set_box(rt, h, x.min(y), x.max(y))?;
                    Ok(V::Void)
                }
                "isPointInside" | "isPointTotalInside" => {
                    let p = v(rt, obj(&a, 0)?)?;
                    Ok(I(if key == "isPointInside" {
                        p.cmpge(x).all() && p.cmple(y).all()
                    } else {
                        p.cmpgt(x).all() && p.cmplt(y).all()
                    }
                    .into()))
                }
                _ => {
                    let (l, r) = edges(rt, obj(&a, 0)?)?;
                    match key {
                        "addInternalBox" => {
                            set_box(rt, h, l.min(x), r.max(y))?;
                            Ok(V::Void)
                        }
                        "getInterpolated" => {
                            let t = num(&a, 1)?;
                            bounds(rt, l.lerp(x, t), r.lerp(y, t))
                        }
                        "isFullInside" => Ok(I((x.cmpge(l).all() && y.cmple(r).all()).into())),
                        _ => Ok(I((x.cmple(r).all() && y.cmpge(l).all()).into())),
                    }
                }
            }
        });
    }
    Ok(O(h))
}
pub(super) fn load(rt: &Rt, h: H) -> Result<Mat4> {
    let mut cols = [0.; 16];
    let v = rt
        .array_elements(field(rt, h, "__matrix")?)
        .filter(|a| a.len() == 16)
        .ok_or_else(TjsError::invalid_param)?;
    for (out, k) in cols.iter_mut().zip(v) {
        *out = k.to_real()? as f32
    }
    Ok(Mat4::from_cols_array(&cols))
}
pub(super) fn save(rt: &mut Rt, h: H, m: Mat4) -> Result<()> {
    if !m.is_finite() {
        return Err(err("invalid matrix"));
    }
    let a = rt.alloc_array_object(m.to_cols_array().into_iter().map(|x| F(x.into())).collect());
    rt.set_object_member(h, "__matrix", O(a));
    rt.set_object_member(h, "__identity", I((m == Mat4::IDENTITY).into()));
    Ok(())
}
pub(super) fn matrix(rt: &mut Rt, m: Mat4) -> Result<V> {
    let h = rt.alloc_ordinary_object();
    rt.add_object_class_info(h, "matrix4");
    save(rt, h, m)?;
    for key in [
        "buildNDCToDCMatrix",
        "buildShadowMatrix",
        "buildTextureTransform",
        "transformPlane_new",
        "buildCameraLookAtMatrixLH",
        "buildCameraLookAtMatrixRH",
        "buildProjectionMatrixOrthoLH",
        "buildProjectionMatrixOrthoRH",
        "buildProjectionMatrixPerspectiveFovLH",
        "buildProjectionMatrixPerspectiveFovRH",
        "buildProjectionMatrixPerspectiveLH",
        "buildProjectionMatrixPerspectiveRH",
        "getDefinitelyIdentityMatrix",
        "setDefinitelyIdentityMatrix",
        "getInverse",
        "getInversePrimitive",
        "getRotationDegrees",
        "getScale",
        "getTranslation",
        "interpolate",
        "inverseRotateVect",
        "inverseTranslateVect",
        "isIdentity",
        "isIdentity_integer_base",
        "makeIdentity",
        "makeInverse",
        "setbyproduct",
        "setbyproduct_nocheck",
        "setInverseRotationDegrees",
        "setInverseRotationRadians",
        "setInverseTranslation",
        "setRotationDegrees",
        "setRotationRadians",
        "setTranslation",
        "transformBox",
        "transformBoxEx",
        "translateVect",
        "setTextureRotationCenter",
        "setTextureScale",
        "setTextureScaleCenter",
        "setTextureTranslate",
    ] {
        rt.register_object_native(h, key, move |rt: &mut Rt, _, a: Vec<V>| {
            let mut m = load(rt, h)?;
            let f = |i| num(&a, i);
            let point = |i| v(rt, obj(&a, i)?);
            match key {
                // dec49af9 matrix4.h. The viewport maps pixel centres, and
                // Irrlicht's texture translation lives in the third column.
                "buildNDCToDCMatrix" => {
                    let [l, t, r, b] = accessors::rectangle(rt, obj(&a, 0)?)?.map(|n| n as f32);
                    m = Mat4::from_scale(Vec3::new(
                        (r - l - 0.75) * 0.5,
                        -(b - t - 0.75) * 0.5,
                        f(1)?,
                    ));
                    m.w_axis = Vec4::new((l + r - 1.) * 0.5, (t + b - 1.) * 0.5, 0., 1.);
                }
                "buildShadowMatrix" => {
                    let plane = obj(&a, 1)?;
                    let light = point(0)?;
                    let normal = Vec3::from(vector(rt, plane, "normal")?).normalize_or_zero();
                    let direction = light.extend(if a.len() > 2 { f(2)? } else { 1. });
                    let d = rt.object_member(plane, "d").to_real()? as f32;
                    m = Mat4::IDENTITY * normal.dot(light)
                        - Mat4::from_cols(
                            direction * normal.x,
                            direction * normal.y,
                            direction * normal.z,
                            direction * d,
                        );
                }
                "buildTextureTransform" => {
                    let (s, c) = f(0)?.sin_cos();
                    let (center, tr, scale) = (point(1)?, point(2)?, point(3)?);
                    m = Mat4::from_cols(
                        Vec4::new(c * scale.x, s * scale.y, 0., 0.),
                        Vec4::new(-s * scale.x, c * scale.y, 0., 0.),
                        Vec4::new(
                            c * scale.x * center.x - s * center.y + tr.x,
                            s * scale.y * center.x + c * center.y + tr.y,
                            1.,
                            0.,
                        ),
                        Vec4::W,
                    );
                }
                "transformPlane_new" => {
                    let plane = obj(&a, 0)?;
                    let normal = field(rt, plane, "normal")?;
                    let n = m.transform_vector3(v(rt, normal)?);
                    let d =
                        rt.object_member(plane, "d").to_real()? - m.w_axis.truncate().dot(n) as f64;
                    if !n.is_finite() || !d.is_finite() {
                        return Err(err("invalid plane"));
                    }
                    assign(rt, normal, n);
                    rt.set_object_member(plane, "d", F(d));
                    return Ok(V::Void);
                }
                "getDefinitelyIdentityMatrix" => return Ok(rt.object_member(h, "__identity")),
                "setDefinitelyIdentityMatrix" => {
                    rt.set_object_member(
                        h,
                        "__identity",
                        I(a.first().is_some_and(V::is_truthy).into()),
                    );
                    return Ok(V::Void);
                }
                "isIdentity" | "isIdentity_integer_base" => {
                    return Ok(I(m.abs_diff_eq(Mat4::IDENTITY, 1e-6).into()));
                }
                "makeIdentity" => m = Mat4::IDENTITY,
                "getScale" => return vec_obj(rt, Vec3::new(m.x_axis.x, m.y_axis.y, m.z_axis.z)),
                "getTranslation" => return vec_obj(rt, m.w_axis.truncate()),
                "getRotationDegrees" => {
                    let (z, y, x) = Quat::from_mat4(&m).to_euler(EulerRot::ZYX);
                    return vec_obj(
                        rt,
                        Vec3::from([x, y, z].map(|r| r.to_degrees().rem_euclid(360.))),
                    );
                }
                "setTranslation" | "setInverseTranslation" => {
                    m.w_axis = (if key == "setTranslation" {
                        point(0)?
                    } else {
                        -point(0)?
                    })
                    .extend(1.)
                }
                "setRotationDegrees"
                | "setInverseRotationDegrees"
                | "setRotationRadians"
                | "setInverseRotationRadians" => {
                    let a = point(0)?
                        * if key.ends_with("Degrees") {
                            std::f32::consts::PI / 180.
                        } else {
                            1.
                        };
                    let mut r = Quat::from_euler(EulerRot::ZYX, a.z, a.y, a.x);
                    if key.contains("Inverse") {
                        r = r.conjugate()
                    }
                    let t = m.w_axis;
                    m = Mat4::from_quat(r);
                    m.w_axis = t;
                }
                "setbyproduct" | "setbyproduct_nocheck" => {
                    m = load(rt, obj(&a, 0)?)? * load(rt, obj(&a, 1)?)?
                }
                "makeInverse" | "getInverse" | "getInversePrimitive" => {
                    if m.determinant().abs() < 1e-12 {
                        return Ok(I(0));
                    }
                    save(
                        rt,
                        if key == "makeInverse" { h } else { obj(&a, 0)? },
                        m.inverse(),
                    )?;
                    return Ok(I(1));
                }
                "interpolate" => {
                    let other = load(rt, obj(&a, 0)?)?;
                    let t = f(1)?;
                    return matrix(rt, m * (1. - t) + other * t);
                }
                "translateVect" | "inverseTranslateVect" | "inverseRotateVect" => {
                    let p = point(0)?;
                    let q = match key {
                        "translateVect" => p + m.w_axis.truncate(),
                        "inverseTranslateVect" => p - m.w_axis.truncate(),
                        _ => m.transpose().transform_vector3(p),
                    };
                    assign(rt, obj(&a, 0)?, q);
                    return Ok(V::Void);
                }
                "transformBox" | "transformBoxEx" => {
                    let b = obj(&a, 0)?;
                    let (x, y) = edges(rt, b)?;
                    let center = m.transform_point3((x + y) * 0.5);
                    let half = (y - x) * 0.5;
                    let extent = m.x_axis.truncate().abs() * half.x
                        + m.y_axis.truncate().abs() * half.y
                        + m.z_axis.truncate().abs() * half.z;
                    set_box(rt, b, center - extent, center + extent)?;
                    return Ok(V::Void);
                }
                "buildCameraLookAtMatrixLH" | "buildCameraLookAtMatrixRH" => {
                    let (eye, at, up) = (point(0)?, point(1)?, point(2)?.normalize_or_zero());
                    if (at - eye).cross(up).length_squared() < 1e-12 {
                        return Err(err("invalid view"));
                    }
                    m = if key.ends_with("LH") {
                        Mat4::look_at_lh(eye, at, up)
                    } else {
                        Mat4::look_at_rh(eye, at, up)
                    }
                }
                "setTextureTranslate" => {
                    m.z_axis.x = f(0)?;
                    m.z_axis.y = f(1)?;
                }
                "setTextureScale" | "setTextureScaleCenter" => {
                    m.x_axis.x = f(0)?;
                    m.y_axis.y = f(1)?;
                    if key.ends_with("Center") {
                        m.z_axis.x = (1. - f(0)?) * 0.5;
                        m.z_axis.y = (1. - f(1)?) * 0.5;
                    }
                }
                "setTextureRotationCenter" => {
                    let (s, c) = f(0)?.sin_cos();
                    m.x_axis = Vec4::new(c, -s, 0., 0.);
                    m.y_axis = Vec4::new(s, c, 0., 0.);
                    m.z_axis.x = 0.5 * (1. - c - s);
                    m.z_axis.y = 0.5 * (1. - c + s);
                }
                _ => {
                    let (x, y, n, z) = (f(0)?, f(1)?, f(2)?, f(3)?);
                    if !(x > 0. && y > 0. && z > n && n >= 0.) {
                        return Err(err("invalid projection"));
                    }
                    let left = key.ends_with("LH");
                    if key.contains("Ortho") {
                        m = if left {
                            Mat4::orthographic_lh(-x / 2., x / 2., -y / 2., y / 2., n, z)
                        } else {
                            Mat4::orthographic_rh(-x / 2., x / 2., -y / 2., y / 2., n, z)
                        };
                    } else {
                        let (fov, aspect) = if key.contains("Fov") {
                            (x, y)
                        } else {
                            (2. * (y / (2. * n)).atan(), x / y)
                        };
                        if n <= 0. || fov >= std::f32::consts::PI {
                            return Err(err("invalid frustum"));
                        }
                        m = if left {
                            Mat4::perspective_lh(fov, aspect, n, z)
                        } else {
                            Mat4::perspective_rh(fov, aspect, n, z)
                        }
                    }
                }
            }
            save(rt, h, m)?;
            Ok(O(h))
        });
    }
    Ok(O(h))
}
