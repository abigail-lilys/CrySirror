// SPDX-License-Identifier: MPL-2.0
//! Scene services and text nodes from drawdeviceIrrlicht dec49af9.
use super::*;
use V::{Integer as I, Object as O, Real as F, String as Str};
use glam::{Mat4, Vec3};
pub(super) fn frustum(rt: &mut Rt, c: H) -> Result<V> {
    let mut cam = Camera {
        near: 0.1,
        far: 1000.,
        transform: transform(rt, c)?,
        lens: Lens::Perspective {
            degrees: 60.,
            aspect: 1.,
        },
        target: None,
    };
    let inv = node::projection(rt, c, &mut cam)?.inverse();
    if !inv.is_finite() {
        return Err(err("singular projection"));
    }
    let o = rt.alloc_ordinary_object();
    rt.add_object_class_info(o, "SViewFrustum");
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = -lo;
    for i in 0..8 {
        let coord = |bit| if (i & (1i32 << bit)) == 0 { -1. } else { 1. };
        let p = node::flip().transform_point3(inv.project_point3(Vec3::new(
            coord(0),
            coord(1),
            coord(2),
        )));
        if !p.is_finite() {
            return Err(err("infinite frustum"));
        }
        lo = lo.min(p);
        hi = hi.max(p);
        let v = value(rt, "vector3df", &p.to_array().map(|x| F(x.into())))?;
        rt.set_object_member(o, format!("corner{i}"), O(v));
    }
    let bounds = math::bounds(rt, lo, hi)?;
    rt.set_object_member(o, "boundingBox", bounds);
    Ok(O(o))
}
pub(super) fn dummy(rt: &mut Rt, m: H, a: Vec<V>) -> Result<V> {
    let v = rt.call_object_method(m, "addEmptySceneNode", a)?;
    let n = v.object_handle().ok_or_else(TjsError::invalid_param)?;
    rt.add_object_class_info(n, "IDummyTransformationSceneNode");
    let mat = math::matrix(rt, Mat4::IDENTITY)?;
    rt.set_object_member(n, "__kind", Str("addDummyTransformationSceneNode".into()));
    rt.set_object_member(n, "__matrix", mat);
    rt.register_object_native(
        n,
        "getRelativeTransformationMatrix",
        move |rt: &mut Rt, _, _| Ok(rt.object_member(n, "__matrix")),
    );
    Ok(v)
}
fn text_node(rt: &mut Rt, m: H, op: &str, a: &[V]) -> Result<V> {
    let billboard = op == "addBillboardTextSceneNode";
    let text = string(a, 1, op)?;
    let color = |i: usize, def: i64| a.get(i).cloned().unwrap_or(I(def));
    let dim = if billboard && a.get(3).and_then(object_arg).is_some() {
        a[3].clone()
    } else {
        O(value(rt, "dimension2df", &[I(10), I(10)])?)
    };
    let parent = color(if billboard { 2 } else { 3 }, 0);
    let top = if billboard {
        color(6, 0xffffffff)
    } else {
        color(2, 0x64ffffff)
    };
    let bottom = if billboard {
        color(7, 0xffffffff)
    } else {
        top.clone()
    };
    let args = vec![parent, dim, color(4, 0), color(5, -1), top, bottom];
    let result = rt.call_object_method(m, "addBillboardSceneNode", args)?;
    let n = result.object_handle().ok_or_else(TjsError::invalid_param)?;
    rt.add_object_class_info(n, "ITextSceneNode");
    rt.set_object_member(n, "__text", Str(text));
    rt.set_object_member(n, "__pixelText", I((!billboard).into()));
    rt.set_object_member(n, "__kind", Str(op.into()));
    rt.register_object_native(n, "setText", move |rt: &mut Rt, _, a: Vec<V>| {
        rt.set_object_member(n, "__text", Str(string(&a, 0, "text")?));
        Ok(V::Void)
    });
    rt.register_object_native(n, "setTextColor", move |rt: &mut Rt, _, a: Vec<V>| {
        rt.call_object_method(n, "setColor2", a)
    });
    Ok(result)
}
pub(super) fn glyphs(
    rt: &Rt,
    n: H,
) -> Result<Option<crysirror_puppet::cpu_snapshot::SnapshotTexture>> {
    let text = rt.object_member(n, "__text").to_tjs_string()?;
    if text.is_empty() {
        return Ok(None);
    }
    let host = rt.host();
    let lib = host
        .fonts
        .library
        .as_deref()
        .ok_or_else(|| err("text needs project font"))?;
    let layout = host
        .text_measurement
        .as_deref()
        .ok_or_else(|| err("font layout unavailable"))?;
    let span = crysirror_text::simple_ink::Span {
        font: &host.font,
        text: &text,
        size: 16,
        offset_y: 0,
        style: [false; 3],
    };
    let Some(cell) =
        crysirror_text::simple_ink::raster(lib, layout, std::iter::once(span)).map_err(err)?
    else {
        return Ok(None);
    };
    let rgba: Vec<_> = cell
        .coverage
        .into_iter()
        .flat_map(|a| [255, 255, 255, (a * 255.).round() as u8])
        .collect();
    Ok(Some(crysirror_puppet::cpu_snapshot::SnapshotTexture {
        size: [cell.width as u32, cell.height as u32],
        rgba: rgba.into(),
    }))
}
pub(super) fn install(rt: &mut Rt, m: H, d: H) {
    for (op, key, class) in [
        ("getSceneNodeFactory", "__factory", "ISceneNodeFactory"),
        (
            "getDefaultSceneNodeFactory",
            "__factory",
            "ISceneNodeFactory",
        ),
        (
            "getSceneNodeAnimatorFactory",
            "__anims",
            "ISceneNodeAnimatorFactory",
        ),
        ("getParameters", "__params", "IAttributes"),
    ] {
        if !rt.has_object_member(m, key) {
            let s = rt.alloc_ordinary_object();
            rt.add_object_class_info(s, class);
            rt.set_object_member(s, "__manager", O(m));
            rt.set_object_member(m, key, O(s));
            if key == "__factory" {
                rt.register_object_native(s, "addSceneNode", move |rt: &mut Rt, _, a| {
                    rt.call_object_method(m, "addSceneNode", a)
                });
            }
        }
        rt.register_object_native(m, op, move |rt: &mut Rt, _, a: Vec<V>| {
            if matches!(op, "getSceneNodeFactory" | "getSceneNodeAnimatorFactory")
                && need_int(&a, 0, op)? != 0
            {
                return Ok(V::Null);
            }
            Ok(rt.object_member(m, key))
        });
    }
    rt.register_object_native(m, "getMeshManipulator", move |rt: &mut Rt, _, _| {
        Ok(rt.object_member(d, "__manipulator"))
    });
    for op in [
        "addTextSceneNode",
        "addBillboardTextSceneNode",
        "addQuake3SceneNode",
        "registerNodeForRendering",
        "postEventFromUser",
    ] {
        rt.register_object_native(m, op, move |rt: &mut Rt, _, a: Vec<V>| {
            let n = match op {
                "addBillboardTextSceneNode" => 8,
                "addTextSceneNode" => 6,
                "addQuake3SceneNode" => 4,
                "registerNodeForRendering" => 2,
                _ => 1,
            };
            if a.len() < n {
                return Err(TjsError::bad_param_count());
            }
            match op {
                "addQuake3SceneNode" => {
                    let mesh = field(rt, obj(&a, 0)?, "mesh")?;
                    let v = rt.call_object_method(
                        m,
                        "addMeshSceneNode",
                        vec![
                            O(mesh),
                            a.get(2).cloned().unwrap_or(V::Null),
                            I(int(&a, 3, -1)?),
                        ],
                    )?;
                    let n = v.object_handle().ok_or_else(TjsError::invalid_param)?;
                    if let Some(shader) = a.get(1).and_then(object_arg) {
                        for (k, op) in [
                            ("texture", "setMaterialTexture"),
                            ("materialType", "setMaterialType"),
                        ] {
                            let arg = rt.object_member(shader, k);
                            if !matches!(arg, V::Void) {
                                rt.call_object_method(
                                    n,
                                    op,
                                    if k == "texture" {
                                        vec![I(0), arg]
                                    } else {
                                        vec![arg]
                                    },
                                )?;
                            }
                        }
                    }
                    Ok(v)
                }
                "registerNodeForRendering" => {
                    let n = obj(&a, 0)?;
                    if field(rt, n, "__mgr")? != m || rt.object_member(n, "__removed").is_truthy() {
                        return Ok(I(0));
                    }
                    let pass = int(&a, 1, 0)?;
                    rt.set_object_member(n, "__renderPass", I(pass));
                    Ok(I(1))
                }
                "postEventFromUser" => {
                    let event = obj(&a, 0)?;
                    if !rt.object_class_infos(event).iter().any(|n| n == "SEvent") {
                        return Err(TjsError::invalid_param());
                    }
                    let Some(cam) = rt.object_member(m, "activeCamera").object_handle() else {
                        return Ok(I(0));
                    };
                    if !rt.object_member(cam, "inputReceiverEnabled").is_truthy() {
                        return Ok(I(0));
                    }
                    for name in ["OnEvent", "onEvent"] {
                        if rt.has_object_member(cam, name) {
                            return rt.call_object_method(cam, name, a);
                        }
                    }
                    Ok(I(0))
                }
                _ => text_node(rt, m, op, &a),
            }
        });
    }
}
