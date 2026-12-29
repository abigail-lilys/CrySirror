// SPDX-License-Identifier: MPL-2.0
//! drawdeviceIrrlicht at dec49af9, CSceneNodeAnimator*.cpp. Simulation
//! timestamps advance on drawAll; repeated draws at one tick are idempotent.
use super::*;
pub(super) fn read(rt: &Rt, h: H) -> Result<[f32; 3]> {
    let n = |k| rt.object_member(h, k).to_real().map(|v| v as f32);
    Ok([n("x")?, n("y")?, n("z")?])
}
pub(super) fn set(rt: &mut Rt, h: H, k: &str, v: [f32; 3]) -> Result<()> {
    let o = field(rt, h, k)?;
    for (key, n) in ["x", "y", "z"].into_iter().zip(v) {
        rt.set_object_member(o, key, V::Real(n as f64));
    }
    Ok(())
}
fn cross([a, b, c]: [f32; 3], [x, y, z]: [f32; 3]) -> [f32; 3] {
    [b * z - c * y, c * x - a * z, a * y - b * x]
}
fn normal(v: [f32; 3]) -> Result<[f32; 3]> {
    let len = v[0].hypot(v[1]).hypot(v[2]);
    if !len.is_finite() || len == 0. {
        return Err(err("invalid direction"));
    }
    Ok(v.map(|n| n / len))
}
pub(super) fn register(rt: &mut Rt, m: H) {
    for (name, arity) in [
        ("createRotationAnimator", 1),
        ("createDeleteAnimator", 1),
        ("createFlyStraightAnimator", 4),
        ("createFlyCircleAnimator", 4),
    ] {
        rt.register_object_native(m, name, move |rt: &mut Rt, _, mut a: Vec<V>| {
            if a.len() < arity {
                return Err(TjsError::bad_param_count());
            }
            for x in &mut a {
                if let Some(h) = x.object_handle() {
                    let v = read(rt, h)?;
                    *x = V::Object(value(rt, "vector3df", &v.map(|n| V::Real(n as f64)))?);
                }
            }
            let h = rt.alloc_ordinary_object();
            rt.add_object_class_info(h, "ISceneNodeAnimator");
            rt.set_object_member(h, "__type", V::String(name.into()));
            rt.set_object_member(h, "__start", V::Integer(rt.host().now as i64));
            let args = rt.alloc_array_object(a);
            rt.set_object_member(h, "__parameters", V::Object(args));
            methods(rt, h);
            Ok(V::Object(h))
        });
    }
}
pub(super) fn attach(rt: &mut Rt, node: H) {
    for name in ["addAnimator", "removeAnimator", "removeAnimators"] {
        rt.register_object_native(node, name, move |rt: &mut Rt, _, a: Vec<V>| {
            let mut list = rt
                .object_member(node, "__animators")
                .object_handle()
                .and_then(|h| rt.array_elements(h))
                .unwrap_or_default()
                .to_vec();
            if name == "removeAnimators" {
                list.clear()
            } else {
                let anim = obj(&a, 0)?;
                if !rt.has_object_member(anim, "__parameters") {
                    return Err(err("not an animator"));
                }
                list.retain(|v| v.object_handle() != Some(anim));
                if name == "addAnimator" {
                    if list.len() >= 128 {
                        return Err(err("animator limit"));
                    }
                    list.push(V::Object(anim))
                }
            }
            let items = rt.alloc_array_object(list);
            rt.set_object_member(node, "__animators", V::Object(items));
            Ok(V::Void)
        });
    }
}
pub(super) fn animate(rt: &mut Rt, node: H) -> Result<()> {
    let Some(h) = rt.object_member(node, "__animators").object_handle() else {
        return Ok(());
    };
    let list = rt
        .array_elements(h)
        .ok_or_else(TjsError::invalid_param)?
        .to_vec();
    for v in list {
        let id = v.object_handle().ok_or_else(TjsError::invalid_param)?;
        tick(rt, id, node, rt.host().now)?;
    }
    Ok(())
}

pub(super) fn methods(rt: &mut Rt, id: H) {
    rt.register_object_native(id, "getType", move |rt: &mut Rt, _, _| {
        Ok(V::Integer(
            match rt.object_member(id, "__type").to_tjs_string()?.as_str() {
                "createFlyCircleAnimator" => 0,
                "createFlyStraightAnimator" => 1,
                "followSpline" => 2,
                "createRotationAnimator" => 3,
                "texture" => 4,
                "createDeleteAnimator" => 5,
                "createCollisionResponseAnimator" => 6,
                _ => 8,
            },
        ))
    });
    rt.register_object_native(id, "animateNode", move |rt: &mut Rt, _, a: Vec<V>| {
        let node = obj(&a, 0)?;
        field(rt, node, "__mgr")?;
        tick(rt, id, node, need_int(&a, 1, "timeMs")? as u32 as u64)?;
        Ok(V::Void)
    });
    // ISceneNodeAnimator.h in this version returns null for classes without
    // a clone override, including the supplied built-in animators.
    rt.register_object_native(id, "createClone", |_: &mut Rt, _, _| Ok(V::Null));
}
fn tick(rt: &mut Rt, id: H, node: H, now: u64) -> Result<()> {
    let t = now.saturating_sub(integer(rt, id, "__start")? as u64);
    let args = rt
        .array_elements(field(rt, id, "__parameters")?)
        .ok_or_else(TjsError::invalid_param)?
        .to_vec();
    let point = |i| read(rt, obj(&args, i)?);
    let num = |i: usize| {
        args.get(i)
            .ok_or_else(TjsError::bad_param_count)?
            .to_real()
            .map(|v| v as f32)
    };
    match rt.object_member(id, "__type").to_tjs_string()?.as_str() {
        "createCollisionResponseAnimator" => collision::step(rt, id, node, t, num(0)?)?,
        "texture" if args.len() > 2 => {
            let n = args.len() - 2;
            let frame = t / (num(0)? as u64).max(1);
            let index = if args[1].is_truthy() {
                frame % n as u64
            } else {
                frame.min(n as u64 - 1)
            };
            rt.set_object_member(node, "__texture", args[index as usize + 2].clone());
        }
        "followSpline" if args.len() > 2 => {
            let n = args.len() - 2;
            let dt = t as f32 * num(0)? * 0.001;
            let i = dt.floor().rem_euclid(n as f32) as usize;
            let mut keys = [[0.; 3]; 4];
            for (j, key) in keys.iter_mut().enumerate() {
                *key = point(2 + (i + j + n - 1) % n)?;
            }
            let v =
                crysirror_scene::vertex_animation::cardinal_segment(keys, dt - dt.floor(), num(1)?);
            set(rt, node, "position", v)?;
        }
        "texture" | "followSpline" => {}
        "createDeleteAnimator" => {
            if t >= num(0)? as u64 {
                rt.set_object_member(node, "__removed", V::Integer(1))
            }
        }
        "createRotationAnimator" => {
            let rotation = vector(rt, node, "rotation")?;
            let step = point(0)?;
            let tag = format!("__lastRotation{}", id.0);
            let delta = t.saturating_sub(integer(rt, node, &tag)? as u64) as f32 / 10.;
            set(
                rt,
                node,
                "rotation",
                std::array::from_fn(|i| rotation[i] + step[i] * delta),
            )?;
            rt.set_object_member(node, tag, V::Integer(t as i64));
        }
        "createFlyStraightAnimator" => {
            let (a, b) = (point(0)?, point(1)?);
            let f = t as f32 / num(2)?.max(1.);
            let f = if args.get(3).is_some_and(V::is_truthy) {
                f.fract()
            } else {
                f.min(1.)
            };
            set(
                rt,
                node,
                "position",
                std::array::from_fn(|i| a[i] + (b[i] - a[i]) * f),
            )?;
        }
        "createFlyCircleAnimator" => {
            let center = point(0)?;
            let radius = num(1)?;
            let (s, c) = (t as f32 * num(2)?).sin_cos();
            let dir = normal(point(3)?)?;
            let v = normal(cross(
                if dir[1] != 0. {
                    [1., 0., 0.]
                } else {
                    [0., 1., 0.]
                },
                dir,
            ))?;
            let u = normal(cross(v, dir))?;
            set(
                rt,
                node,
                "position",
                std::array::from_fn(|i| center[i] + radius * (u[i] * c + v[i] * s)),
            )?;
        }
        _ => return Err(err("invalid animator")),
    }
    Ok(())
}

pub(super) fn sequence(rt: &mut Rt, op: &str, args: Vec<V>) -> V {
    use V::{Integer as I, Object as O, String as Str};
    let a = rt.alloc_ordinary_object();
    rt.add_object_class_info(a, "ISceneNodeAnimator");
    rt.set_object_member(a, "__type", Str(op.into()));
    rt.set_object_member(a, "__start", I(rt.host().now as i64));
    let params = rt.alloc_array_object(args);
    rt.set_object_member(a, "__parameters", O(params));
    methods(rt, a);
    O(a)
}
