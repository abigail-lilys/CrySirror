// SPDX-License-Identifier: MPL-2.0
//! Main.cpp NCB_PROPERTY2, NCB_PROPERTY_RO2 and NCB_IRR_PROPERTY2 expose
//! explicit methods alongside the property. Use the same native access path.
use super::*;
use V::{Integer as I, Object as O};

pub(super) fn bind(rt: &mut Rt, h: H, items: &[(&'static str, &'static str, &'static str)]) {
    for &(prop, get, set) in items {
        if !rt.has_object_member(h, get) {
            rt.register_object_native(h, get, move |rt: &mut Rt, _, _| {
                rt.resolve_object_member(h, prop)
            });
        }
        if !set.is_empty() && !rt.has_object_member(h, set) {
            rt.register_object_native(h, set, move |rt: &mut Rt, _, a: Vec<V>| {
                let v = a.first().ok_or_else(TjsError::bad_param_count)?.clone();
                if prop == "parent"
                    && let Some(p) = v.object_handle()
                {
                    node::attach(rt, p, h)?;
                } else {
                    rt.put_object_member(h, prop, v)?;
                    if prop == "projectionMatrix"
                        && let Some(v) = a.get(1)
                    {
                        rt.set_object_member(h, "orthogonal", I(v.is_truthy().into()))
                    }
                }
                Ok(V::Void)
            });
        }
    }
}
pub(super) fn node_methods(rt: &mut Rt, h: H, m: H, kind: &str) {
    bind(
        rt,
        h,
        &[
            (
                "automaticCulling",
                "getAutomaticCulling",
                "setAutomaticCulling",
            ),
            ("id", "getID", "setID"),
            ("name", "getName", "setName"),
            ("parent", "getParent", "setParent"),
            ("position", "getPosition", "setPosition"),
            ("rotation", "getRotation", "setRotation"),
            ("scale", "getScale", "setScale"),
            (
                "triangleSelector",
                "getTriangleSelector",
                "setTriangleSelector",
            ),
            (
                "debugDataVisible",
                "isDebugDataVisible",
                "setDebugDataVisible",
            ),
            ("visible", "isVisible", "setVisible"),
        ],
    );
    match kind {
        "addMeshSceneNode"
        | "addAnimatedMeshSceneNode"
        | "addWaterSurfaceSceneNode"
        | "addTerrainSceneNode" => {
            rt.set_object_member(h, "readOnlymaterials", I(0));
            bind(
                rt,
                h,
                &[
                    ("mesh", "getMesh", "setMesh"),
                    (
                        "readOnlymaterials",
                        "isReadOnlyMaterials",
                        "setReadOnlyMaterials",
                    ),
                ],
            );
        }
        "addCameraSceneNode" => bind(
            rt,
            h,
            &[
                ("aspectRatio", "getAspectRatio", "setAspectRatio"),
                ("farValue", "getFarValue", "setFarValue"),
                ("fov", "getFOV", "setFOV"),
                ("nearValue", "getNearValue", "setNearValue"),
                (
                    "projectionMatrix",
                    "getProjectionMatrix",
                    "setProjectionMatrix",
                ),
                ("target", "getTarget", "setTarget"),
                ("upVector", "getUpVector", "setUpVector"),
                (
                    "inputReceiverEnabled",
                    "isInputReceiverEnabled",
                    "setInputReceiverEnabled",
                ),
                ("orthogonal", "isOrthogonal", "setIsOrthogonal"),
            ],
        ),
        "addBillboardSceneNode" | "addBillboardTextSceneNode" => {
            bind(rt, h, &[("size", "getSize", "setSize")])
        }
        _ => (),
    }
    rt.register_object_native(h, "clone", move |rt: &mut Rt, _, a: Vec<V>| {
        graph::clone_node(rt, m, h, &a)
    });
    for (name, read) in [
        ("serializeAttributes", false),
        ("deserializeAttributes", true),
    ] {
        rt.register_object_native(h, name, move |rt: &mut Rt, _, a: Vec<V>| {
            let attrs = obj(&a, 0)?;
            if !rt
                .object_class_infos(attrs)
                .iter()
                .any(|k| k == "IAttributes")
            {
                return Err(err("expected IAttributes"));
            }
            let (src, dst) = if read { (attrs, h) } else { (h, attrs) };
            for (slot, attr) in [
                ("id", "Id"),
                ("name", "Name"),
                ("visible", "Visible"),
                ("automaticCulling", "AutomaticCulling"),
                ("debugDataVisible", "DebugDataVisible"),
                ("__debugObject", "IsDebugObject"),
                ("readOnlymaterials", "ReadOnlyMaterials"),
                ("position", "Position"),
                ("rotation", "Rotation"),
                ("scale", "Scale"),
                ("target", "Target"),
                ("upVector", "UpVector"),
                ("fov", "Fovy"),
                ("nearValue", "ZNear"),
                ("farValue", "ZFar"),
                ("aspectRatio", "Aspect"),
                ("__size", "Size"),
                ("__radius", "Radius"),
                ("__text", "Text"),
                ("__speed", "FramesPerSecond"),
                ("__loop", "Looping"),
                ("waveHeight", "WaveHeight"),
                ("waveSpeed", "WaveSpeed"),
                ("waveLength", "WaveLength"),
            ] {
                let (from, to) = if read { (attr, slot) } else { (slot, attr) };
                let mut v = rt.object_member(src, from);
                if matches!(v, V::Void) {
                    continue;
                }
                if matches!(
                    slot,
                    "position" | "rotation" | "scale" | "target" | "upVector"
                ) {
                    let point = vector(rt, src, from)?;
                    v = O(value(rt, "vector3df", &point.map(|x| V::Real(x.into())))?)
                }
                rt.set_object_member(dst, to, v);
            }
            Ok(V::Void)
        });
    }
}
pub(super) fn rectangle(rt: &Rt, h: H) -> Result<[i64; 4]> {
    let n = |k: &str| integer(rt, h, k).map(|x| i64::from(x as i32));
    if rt.has_object_member(h, "__left") {
        return Ok([n("__left")?, n("__top")?, n("right")?, n("bottom")?]);
    }
    if rt.has_object_member(h, "left") {
        return Ok([n("left")?, n("top")?, n("right")?, n("bottom")?]);
    }
    let (x, y) = (n("x")?, n("y")?);
    if rt.has_object_member(h, "width") {
        Ok([x, y, x + n("width")?, y + n("height")?])
    } else if rt.has_object_member(h, "w") {
        Ok([x, y, x + n("w")?, y + n("h")?])
    } else {
        Ok([x, y, n("x2")?, n("y2")?])
    }
}
fn store(rt: &mut Rt, h: H, r: [i64; 4]) {
    for (k, v) in ["__left", "__top", "right", "bottom"].into_iter().zip(r) {
        rt.set_object_member(h, k, I(i64::from(v as i32)));
    }
}
pub(super) fn rect(rt: &mut Rt, h: H) -> Result<()> {
    store(rt, h, rectangle(rt, h)?);
    for (k, axis, origin) in [
        ("left", 0, true),
        ("top", 1, true),
        ("width", 0, false),
        ("height", 1, false),
    ] {
        rt.register_object_native_property(
            h,
            k,
            move |rt, _| {
                let r = rectangle(rt, h)?;
                Ok(I(if origin {
                    r[axis]
                } else {
                    r[axis + 2] - r[axis]
                }))
            },
            move |rt, _, v| {
                let mut r = rectangle(rt, h)?;
                let n = i64::from(v.to_integer()? as i32);
                if origin {
                    r[axis + 2] += n - r[axis];
                    r[axis] = n
                } else {
                    r[axis + 2] = r[axis] + n
                }
                store(rt, h, r);
                Ok(())
            },
        );
    }
    for key in ["area", "center", "size"] {
        rt.register_object_native_property(
            h,
            key,
            move |rt, _| {
                let [x, y, r, b] = rectangle(rt, h)?;
                let (w, height) = (r - x, b - y);
                Ok(match key {
                    "area" => I(i64::from((w as i32).wrapping_mul(height as i32))),
                    "center" => O(value(rt, "position2di", &[I((x + r) / 2), I((y + b) / 2)])?),
                    _ => O(value(rt, "dimension2di", &[I(w), I(height)])?),
                })
            },
            read_only,
        );
    }
    bind(
        rt,
        h,
        &[
            ("area", "getArea", ""),
            ("center", "getCenter", ""),
            ("size", "getSize", ""),
            ("left", "getLeft", "setLeft"),
            ("top", "getTop", "setTop"),
            ("width", "getWidth", "setWidth"),
            ("height", "getHeight", "setHeight"),
        ],
    );
    for key in [
        "clipAgainst",
        "constrainTo",
        "isPointInside",
        "isRectCollided",
        "isValid",
        "repair",
    ] {
        rt.register_object_native(h, key, move |rt: &mut Rt, _, a: Vec<V>| {
            let [x, y, r, b] = rectangle(rt, h)?;
            match key {
                "isValid" => return Ok(I((r >= x && b >= y).into())),
                "repair" => store(rt, h, [x.min(r), y.min(b), x.max(r), y.max(b)]),
                "isPointInside" => {
                    let o = obj(&a, 0)?;
                    return Ok(I(((x..=r).contains(&integer(rt, o, "x")?)
                        && (y..=b).contains(&integer(rt, o, "y")?))
                    .into()));
                }
                _ => {
                    let [l, t, u, v] = rectangle(rt, obj(&a, 0)?)?;
                    match key {
                        "isRectCollided" => {
                            return Ok(I((r > l && x < u && b > t && y < v).into()));
                        }
                        "clipAgainst" => store(
                            rt,
                            h,
                            [
                                x.max(l).min(r.min(u)),
                                y.max(t).min(b.min(v)),
                                r.min(u),
                                b.min(v),
                            ],
                        ),
                        _ => {
                            let (w, height) = (r - x, b - y);
                            if u - l < w || v - t < height {
                                return Ok(I(0));
                            }
                            let (x, y) = (x.clamp(l, u - w), y.clamp(t, v - height));
                            store(rt, h, [x, y, x + w, y + height]);
                            return Ok(I(1));
                        }
                    }
                }
            }
            Ok(V::Void)
        });
    }
    Ok(())
}
