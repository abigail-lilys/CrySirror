// SPDX-License-Identifier: MPL-2.0
//! Native scene graph objects. Parent links and absolute positions are
//! resolved from current script fields on demand, including between draws.
use super::*;
use V::{Integer as I, Object as O, Real as F};
use glam::{Mat4, Vec3};

pub(super) fn flip() -> Mat4 {
    Mat4::from_scale(Vec3::new(1., 1., -1.))
}
pub(super) fn absolute(rt: &Rt, h: H, relative: bool) -> Result<Mat4> {
    let mut next = Some(h);
    let mut result = Mat4::IDENTITY;
    for _ in 0..64 {
        let Some(n) = next else {
            return Ok(flip() * result * flip());
        };
        result = transform(rt, n)?.matrix() * result;
        next = if relative {
            None
        } else {
            rt.object_member(n, "parent").object_handle()
        };
    }
    Err(err("parent chain limit"))
}
fn vec3(rt: &mut Rt, x: Vec3) -> Result<V> {
    Ok(O(value(
        rt,
        "vector3df",
        &x.to_array().map(|n| F(n.into())),
    )?))
}
pub(super) fn attach(rt: &mut Rt, parent: H, child: H) -> Result<()> {
    if field(rt, parent, "__mgr")? != field(rt, child, "__mgr")? {
        return Err(err("different scene managers"));
    }
    let mut cur = Some(parent);
    for _ in 0..64 {
        let Some(p) = cur else {
            rt.set_object_member(child, "parent", O(parent));
            rt.set_object_member(child, "__removed", I(0));
            return Ok(());
        };
        if p == child {
            return Err(err("cyclic node parent"));
        }
        cur = rt.object_member(p, "parent").object_handle();
    }
    Err(err("node tree limit"))
}
pub(super) fn view(rt: &Rt, h: H) -> Result<Mat4> {
    let eye = absolute(rt, h, false)?.w_axis.truncate();
    let target = Vec3::from(vector(rt, h, "target")?);
    let up = Vec3::from(vector(rt, h, "upVector")?).normalize_or_zero();
    if !(eye.is_finite() && target.is_finite() && up.is_finite())
        || (target - eye).cross(up).length_squared() < 1e-12
    {
        return Err(err("invalid camera direction"));
    }
    Ok(Mat4::look_at_lh(eye, target, up))
}
pub(super) fn projection(rt: &Rt, h: H, cam: &mut Camera) -> Result<Mat4> {
    let num = |k| rt.object_member(h, k).to_real().map(|v| v as f32);
    let (fov, aspect, n, f) = (
        num("fov")?,
        num("aspectRatio")?,
        num("nearValue")?,
        num("farValue")?,
    );
    if !(aspect > 0. && fov > 0. && fov < std::f32::consts::PI && n > 0. && f > n) {
        return Err(err("invalid camera projection"));
    }
    let ortho = rt.object_member(h, "orthogonal").is_truthy();
    let v = view(rt, h)?;
    cam.near = n;
    cam.far = f;
    cam.transform.position = (flip() * v.inverse()).w_axis.truncate().to_array();
    cam.lens = if ortho {
        Lens::Orthographic {
            left: -aspect,
            right: aspect,
            bottom: -1.,
            top: 1.,
        }
    } else {
        Lens::Perspective {
            degrees: fov.to_degrees(),
            aspect,
        }
    };
    let p = if let Some(m) = rt.object_member(h, "projectionMatrix").object_handle() {
        let mut convert = Mat4::IDENTITY;
        convert.z_axis.z = 2.;
        convert.w_axis.z = -1.;
        convert * math::load(rt, m)?
    } else if ortho {
        Mat4::orthographic_rh_gl(-aspect, aspect, -1., 1., n, f) * flip()
    } else {
        Mat4::perspective_rh_gl(fov, aspect, n, f) * flip()
    };
    Ok(p * v * flip())
}
pub(super) fn install(rt: &mut Rt, h: H, m: H, kind: &str) -> Result<()> {
    rt.set_object_member(h, "__mgr", O(m));
    accessors::node_methods(rt, h, m, kind);
    if kind == "addCameraSceneNode" {
        rt.add_object_class_info(h, "ICameraSceneNode");
        rt.register_object_native(h, "getViewFrustum", move |rt: &mut Rt, _, _| {
            services::frustum(rt, h)
        });
        let d = field(rt, m, "__driver")?;
        let size = size(rt, d)?;
        let up = vec3(rt, Vec3::Y)?;
        rt.set_object_member(h, "upVector", up);
        rt.set_object_member(h, "inputReceiverEnabled", I(1));
        rt.set_object_member(h, "orthogonal", I(0));
        rt.set_object_member(h, "projectionMatrix", V::Null);
        for (k, x) in [
            ("fov", std::f64::consts::FRAC_PI_3),
            ("aspectRatio", size[0] as f64 / size[1] as f64),
            ("nearValue", 0.1),
            ("farValue", 10000.),
        ] {
            rt.set_object_member(h, k, F(x));
        }
        rt.register_object_native(h, "getViewMatrix", move |rt: &mut Rt, _, _| {
            math::matrix(rt, view(rt, h)?)
        });
        rt.set_object_member(m, "activeCamera", O(h));
    }
    rt.set_object_member(h, "automaticCulling", I(1));
    rt.set_object_member(h, "debugDataVisible", I(0));
    rt.set_object_member(h, "triangleSelector", V::Null);
    let geometry = !matches!(
        kind,
        "addEmptySceneNode" | "addCameraSceneNode" | "addLightSceneNode"
    );
    for op in [
        "getType",
        "isDebugObject",
        "addChild",
        "removeChild",
        "removeAll",
        "getAbsolutePosition",
        "getRelativeTransformation",
        "getAbsoluteTransformation",
        "updateAbsolutePosition",
        "getBoundingBox",
        "getTransformedBoundingBox",
        "render",
        "getMaterialCount",
        "getMaterial",
        "setMaterialType",
    ] {
        rt.register_object_native(h, op, move |rt: &mut Rt, _, a: Vec<V>| {
            match op {
                "getType" => {
                    return Ok(I(graph::kind(
                        &rt.object_member(h, "__kind").to_tjs_string()?,
                    )));
                }
                "isDebugObject" => {
                    return Ok(I(rt.object_member(h, "__debugObject").is_truthy().into()));
                }
                "getMaterialCount" => {
                    return Ok(I((geometry
                        || rt.has_object_member(h, "__arc")
                        || rt.has_object_member(h, "__emitter"))
                    .into()));
                }
                "getMaterial" => {
                    if (!geometry
                        && !rt.has_object_member(h, "__arc")
                        && !rt.has_object_member(h, "__emitter"))
                        || need_int(&a, 0, op)? != 0
                    {
                        return Err(err("material index"));
                    }
                    return material(rt, h);
                }
                "setMaterialType" => {
                    rt.set_object_member(h, "__materialType", I(need_int(&a, 0, op)?))
                }
                "addChild" => attach(rt, h, obj(&a, 0)?)?,
                "removeChild" => {
                    let child = obj(&a, 0)?;
                    let matched = rt.object_member(child, "parent").object_handle() == Some(h);
                    if matched {
                        rt.set_object_member(child, "parent", V::Null);
                        rt.set_object_member(child, "__removed", I(1))
                    }
                    return Ok(I(matched.into()));
                }
                "removeAll" => {
                    for i in 0..integer(rt, m, "__count")?.clamp(0, 1024) {
                        let child = field(rt, m, &format!("__node{i}"))?;
                        if rt.object_member(child, "parent").object_handle() == Some(h) {
                            rt.set_object_member(child, "parent", V::Null);
                            rt.set_object_member(child, "__removed", I(1));
                        }
                    }
                }
                "getAbsolutePosition" => {
                    return vec3(rt, absolute(rt, h, false)?.w_axis.truncate());
                }
                "getRelativeTransformation" | "getAbsoluteTransformation" => {
                    return math::matrix(rt, absolute(rt, h, op.starts_with("getRelative"))?);
                }
                "updateAbsolutePosition" => {
                    let position = vec3(rt, absolute(rt, h, false)?.w_axis.truncate())?;
                    rt.set_object_member(h, "__absolute", position);
                }
                "getBoundingBox" | "getTransformedBoundingBox" => {
                    let matrix = if op == "getBoundingBox" {
                        Mat4::IDENTITY
                    } else {
                        absolute(rt, h, false)?
                    };
                    if rt.has_object_member(h, "__emitter") {
                        let (lo, hi) = particles::bounds(rt, h, matrix)?;
                        return math::bounds(rt, lo, hi);
                    }
                    if !geometry {
                        let pos = matrix.w_axis.truncate();
                        return math::bounds(rt, pos, pos);
                    }
                    let points = collision::shape(rt, h)?
                        .collision_triangles(&[], true)
                        .map_err(err)?;
                    let (mut lo, mut hi) =
                        (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
                    for [x, y, z] in points.into_iter().flatten() {
                        let v = matrix.transform_point3(Vec3::new(x, y, -z));
                        lo = lo.min(v);
                        hi = hi.max(v)
                    }
                    return math::bounds(rt, lo, hi);
                }
                "render" => render(rt, m, field(rt, m, "__driver")?)?,
                _ => return Err(TjsError::invalid_param()),
            }
            Ok(V::Void)
        });
    }
    Ok(())
}

pub(super) fn material_source(rt: &Rt, h: H) -> H {
    if rt.object_member(h, "readOnlymaterials").is_truthy() {
        rt.object_member(h, "__mesh").object_handle().unwrap_or(h)
    } else {
        h
    }
}
pub(super) const MATERIAL_FIELDS: [(&str, &str); 5] = [
    ("lighting", "__lit"),
    ("fogEnable", "__fog"),
    ("wireframe", "__wire"),
    ("gouraudShading", "__smooth"),
    ("materialType", "__materialType"),
];
pub(super) fn material(rt: &mut Rt, h: H) -> Result<V> {
    if rt.object_member(h, "readOnlymaterials").is_truthy() {
        let copy = lighting::construct(rt, "SMaterial", &[])?;
        let mesh = material_source(rt, h);
        for (k, backing) in MATERIAL_FIELDS {
            rt.set_object_member(copy, k, rt.object_member(mesh, backing));
        }
        return Ok(O(copy));
    }
    if let Some(o) = rt.object_member(h, "__material").object_handle() {
        return Ok(O(o));
    }
    let material = rt.alloc_ordinary_object();
    rt.add_object_class_info(material, "SMaterial");
    for (k, backing) in MATERIAL_FIELDS {
        rt.register_object_native_property(
            material,
            k,
            move |rt, _| Ok(rt.object_member(h, backing)),
            move |rt, _, v| {
                rt.set_object_member(h, backing, v);
                Ok(())
            },
        );
    }
    rt.set_object_member(material, "__node", O(h));
    rt.set_object_member(h, "__material", O(material));
    Ok(O(material))
}
