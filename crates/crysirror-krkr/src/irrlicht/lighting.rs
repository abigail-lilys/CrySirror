// SPDX-License-Identifier: MPL-2.0
//! drawdeviceIrrlicht/Main.cpp ColorfConvertor, ILightSceneNode,
//! IBillboardSceneNode and the device-local dynamic light collection.
use super::*;
use V::{Integer as I, Object as O, Real as F};
use crysirror_scene::primitive_scene::{Environment, PointLight};
use glam::{Mat4, Vec3};
const CHANNELS: [&str; 4] = ["red", "green", "blue", "alpha"];
fn channels(rt: &Rt, v: &V) -> Result<[f64; 4]> {
    if let Some(h) = v.object_handle()
        && !rt.has_object_member(h, "color")
    {
        let mut out = [0., 0., 0., 1.];
        for (i, key) in ["r", "g", "b", "a"].into_iter().enumerate() {
            let val = if let Some(a) = rt.array_elements(h) {
                a.get(i).cloned().unwrap_or(V::Void)
            } else if rt.has_object_member(h, CHANNELS[i]) {
                rt.object_member(h, CHANNELS[i])
            } else {
                rt.object_member(h, key)
            };
            if !matches!(val, V::Void) {
                out[i] = val.to_real()?
            }
        }
        Ok(out)
    } else {
        Ok(driver::color(rt, v)?.map(|x| x as f64 / 255.))
    }
}
fn pack(rgba: [f64; 4]) -> V {
    let [r, g, b, a] = rgba.map(|v| (v * 255.).clamp(0., 255.) as u8);
    I(u32::from_be_bytes([a, r, g, b]).into())
}
fn rgb(rt: &Rt, v: &V) -> Result<[u8; 3]> {
    let [r, g, b, _] = channels(rt, v)?.map(|v| (v * 255.).round() as u8);
    Ok([r, g, b])
}
fn colorf(rt: &mut Rt, c: [f64; 4]) -> H {
    let h = rt.alloc_ordinary_object();
    rt.add_object_class_info(h, "SColorf");
    for (k, n) in CHANNELS.into_iter().zip(c) {
        rt.set_object_member(h, k, F(n))
    }
    rt.register_object_native(
        h,
        "setColorComponentValue",
        move |rt: &mut Rt, _, a: Vec<V>| {
            if let Some(k) = CHANNELS.get(need_int(&a, 0, "component")? as usize) {
                rt.set_object_member(
                    h,
                    *k,
                    F(a.get(1).ok_or_else(TjsError::bad_param_count)?.to_real()?),
                )
            }
            Ok(V::Void)
        },
    );
    rt.register_object_native(h, "toSColor", move |rt: &mut Rt, _, _| {
        let v = pack(channels(rt, &O(h))?);
        Ok(O(value(rt, "SColor", &[v])?))
    });
    interpolation(rt, h, true);
    h
}
pub(super) fn interpolation(rt: &mut Rt, h: H, float: bool) {
    for name in ["getInterpolated", "getInterpolated_quadratic"] {
        rt.register_object_native(h, name, move |rt: &mut Rt, _, a: Vec<V>| {
            let q = name.ends_with("quadratic");
            let d = a
                .get(if q { 2 } else { 1 })
                .ok_or_else(TjsError::bad_param_count)?
                .to_real()?
                .clamp(0., 1.);
            let x = channels(rt, &O(h))?;
            let y = channels(rt, &a[0])?;
            let z = if q { channels(rt, &a[1])? } else { x };
            let t = 1. - d;
            let out = std::array::from_fn(|i| {
                if q {
                    x[i] * t * t + 2. * y[i] * d * t + z[i] * d * d
                } else {
                    y[i] * t + x[i] * d
                }
            });
            Ok(O(if float {
                colorf(rt, out)
            } else {
                value(rt, "SColor", &[pack(out)])?
            }))
        });
    }
    if !float {
        rt.register_object_native(h, "toA1R5G5B5", move |rt: &mut Rt, _, _| {
            let x = integer(rt, h, "color")?;
            Ok(I(((x >> 16) & 0x8000)
                | ((x >> 9) & 0x7c00)
                | ((x >> 6) & 0x3e0)
                | ((x >> 3) & 31)))
        });
    }
}
pub(super) fn construct(rt: &mut Rt, name: &str, a: &[V]) -> Result<H> {
    if name == "SColorf" {
        return Ok(colorf(
            rt,
            channels(rt, a.first().unwrap_or(&I(0xff000000)))?,
        ));
    }
    let h = rt.alloc_ordinary_object();
    rt.add_object_class_info(h, name);
    if name == "SLight" {
        let p = value(rt, "vector3df", &[])?;
        let color = colorf(rt, [1.; 4]);
        rt.set_object_member(h, "position", O(p));
        rt.set_object_member(h, "diffuseColor", O(color));
        rt.set_object_member(h, "radius", F(100.));
    } else if name == "SMaterial" {
        rt.set_object_member(h, "lighting", I(1));
        rt.set_object_member(h, "gouraudShading", I(1));
    } else if name == "triangle3df" {
        for (i, k) in ["pointA", "pointB", "pointC"].into_iter().enumerate() {
            let p = match a.get(i).and_then(object_arg) {
                Some(p) => p,
                None => value(rt, "vector3df", &[])?,
            };
            rt.set_object_member(h, k, O(p));
        }
    } else if name == "plane3df" {
        let n = match a.first().and_then(object_arg) {
            Some(p) => p,
            None => value(rt, "vector3df", &[I(0), I(1), I(0)])?,
        };
        rt.set_object_member(h, "normal", O(n));
        rt.set_object_member(h, "d", a.get(1).cloned().unwrap_or(I(0)));
    }
    Ok(h)
}
pub(super) fn node(rt: &mut Rt, h: H, name: &str, a: &[V]) -> Result<()> {
    match name {
        "addLightSceneNode" => {
            rt.add_object_class_info(h, "ILightSceneNode");
            let light = construct(rt, "SLight", &[])?;
            if let Some(c) = a.get(2).filter(|v| !matches!(v, V::Void | V::Null)) {
                let color = colorf(rt, channels(rt, c)?);
                rt.set_object_member(light, "diffuseColor", O(color));
            }
            if let Some(r) = a.get(3) {
                rt.set_object_member(light, "radius", F(r.to_real()?))
            }
            rt.set_object_member(light, "position", rt.object_member(h, "position"));
            rt.set_object_member(h, "__light", O(light));
            rt.register_object_native(h, "getLightData", move |rt: &mut Rt, _, _| {
                Ok(rt.object_member(h, "__light"))
            });
            rt.register_object_native(h, "setLightData", move |rt: &mut Rt, _, a: Vec<V>| {
                rt.set_object_member(h, "__light", O(obj(&a, 0)?));
                Ok(V::Void)
            });
        }
        "addBillboardSceneNode" => {
            rt.add_object_class_info(h, "IBillboardSceneNode");
            let size = match a.get(1).and_then(object_arg) {
                Some(v) => v,
                None => value(rt, "dimension2df", &[I(10), I(10)])?,
            };
            rt.set_object_member(h, "size", O(size));
            rt.set_object_member(h, "__lit", I(0));
            for (i, key) in ["__top", "__bottom"].into_iter().enumerate() {
                rt.set_object_member(
                    h,
                    key,
                    pack(channels(rt, a.get(4 + i).unwrap_or(&I(0xffffffff)))?),
                )
            }
            for name in ["setColor", "setColor2", "getColor"] {
                rt.register_object_native(h, name, move |rt: &mut Rt, _, a: Vec<V>| {
                    for (i, k) in ["__top", "__bottom"].into_iter().enumerate() {
                        if name == "getColor" {
                            rt.set_object_member(obj(&a, i)?, "color", rt.object_member(h, k))
                        } else {
                            let c = a
                                .get(if name == "setColor2" { 0 } else { i })
                                .ok_or_else(TjsError::bad_param_count)?;
                            rt.set_object_member(h, k, pack(channels(rt, c)?))
                        }
                    }
                    Ok(V::Void)
                });
            }
        }
        _ => (),
    }
    Ok(())
}
pub(super) fn point(rt: &Rt, h: H, pos: Option<Vec3>) -> Result<PointLight> {
    let p = match pos {
        Some(p) => p,
        None => Vec3::from(vector(rt, h, "position")?) * Vec3::new(1., 1., -1.),
    };
    Ok(PointLight {
        position: p.to_array(),
        color: rgb(rt, &rt.object_member(h, "diffuseColor"))?,
        radius: rt.object_member(h, "radius").to_real()? as f32,
    })
}
pub(super) fn driver(rt: &mut Rt, d: H) {
    rt.set_object_member(d, "__lights", I(0));
    for op in [
        "addDynamicLight",
        "getDynamicLight",
        "deleteAllDynamicLights",
        "getMaximalDynamicLightAmount",
        "getDynamicLightCount",
    ] {
        rt.register_object_native(d, op, move |rt: &mut Rt, _, a: Vec<V>| {
            let n = integer(rt, d, "__lights")?;
            if !(0..=32).contains(&n) {
                return Err(err("dynamic light count"));
            }
            match op {
                "getMaximalDynamicLightAmount" => Ok(I(32)),
                "getDynamicLightCount" => Ok(I(n)),
                "getDynamicLight" => {
                    let i = need_int(&a, 0, op)?;
                    if !(0..n).contains(&i) {
                        return Err(err("dynamic light index"));
                    }
                    Ok(rt.object_member(d, &format!("__light{i}")))
                }
                "addDynamicLight" => {
                    if n == 32 {
                        return Ok(I(-1));
                    }
                    let light = obj(&a, 0)?;
                    point(rt, light, None)?;
                    rt.set_object_member(d, &format!("__light{n}"), O(light));
                    rt.set_object_member(d, "__lights", I(n + 1));
                    Ok(I(n))
                }
                _ => {
                    for i in 0..n {
                        rt.delete_object_member(d, &format!("__light{i}"));
                    }
                    rt.set_object_member(d, "__lights", I(0));
                    Ok(V::Void)
                }
            }
        });
    }
}
pub(super) fn finish(rt: &Rt, m: H, d: H, scene: &mut Scene, env: &mut Environment) -> Result<()> {
    for i in 0..integer(rt, d, "__lights")?.clamp(0, 32) {
        env.points
            .push(point(rt, field(rt, d, &format!("__light{i}"))?, None)?)
    }
    let ambient = rt.object_member(m, "__ambientLight");
    if !matches!(ambient, V::Void | V::Null) {
        scene.lights[0].color = rgb(rt, &ambient)?
    } else if !env.points.is_empty() {
        scene.lights.clear()
    }
    Ok(())
}
pub(super) fn world(chain: &[Transform]) -> Mat4 {
    chain.iter().fold(Mat4::IDENTITY, |m, t| m * t.matrix())
}
pub(super) fn face_camera(chain: &mut Vec<Transform>, view: Mat4) {
    let center = world(chain).w_axis.truncate();
    let (x, y, z) = glam::Quat::from_mat4(&view.inverse()).to_euler(glam::EulerRot::XYZ);
    let scale = chain.last().unwrap().scale;
    *chain = vec![Transform {
        position: center.into(),
        rotation: [x, y, z],
        scale,
    }];
}
