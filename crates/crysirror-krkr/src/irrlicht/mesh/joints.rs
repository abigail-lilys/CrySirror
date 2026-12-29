// SPDX-License-Identifier: MPL-2.0
//! CAnimatedMeshSceneNode and IBoneSceneNode. Bone handles are private to
//! the animated instance. Vertex skinning uses the shared skeletal model.
use super::*;
use V::{Integer as I, Object as O};
use crysirror_scene::milkshape::Model;
use glam::{EulerRot, Mat4};

fn rig(rt: &Rt, h: H) -> Result<Option<Arc<Model>>> {
    Ok(resource(rt, field(rt, h, "__mesh")?)?.rig.clone())
}
fn bone(rt: &Rt, h: H, i: usize) -> Result<H> {
    field(rt, h, &format!("__joint{i}"))
}
fn write(rt: &mut Rt, h: H, m: Mat4) -> Result<()> {
    let (s, r, t) = m.to_scale_rotation_translation();
    let (x, y, z) = r.to_euler(EulerRot::XYZ);
    for (k, v) in [
        ("position", t.to_array()),
        ("rotation", [x, y, z].map(f32::to_degrees)),
        ("scale", s.to_array()),
    ] {
        if rt.object_member(h, k).object_handle().is_some() {
            animator::set(rt, h, k, v)?
        } else {
            let o = value(rt, "vector3df", &v.map(|n| V::Real(n.into())))?;
            rt.set_object_member(h, k, O(o));
        }
    }
    Ok(())
}
fn refresh(rt: &mut Rt, h: H, model: &Model, frame: f32) -> Result<()> {
    let pose = model.pose(frame);
    let duration = integer(rt, h, "__transition")?;
    let t = if duration <= 0 {
        1.
    } else {
        (rt.host()
            .now
            .saturating_sub(integer(rt, h, "__stamp")? as u64) as f32
            / duration as f32)
            .min(1.)
    };
    for (i, mut m) in pose.into_iter().enumerate() {
        let o = bone(rt, h, i)?;
        if integer(rt, o, "animationMode")? == 2 {
            continue;
        }
        if t < 1.
            && let Some(b) = rt.object_member(o, "__from").object_handle()
        {
            let (s, r, p) = math::load(rt, b)?.to_scale_rotation_translation();
            let (a, b, c) = m.to_scale_rotation_translation();
            m = Mat4::from_scale_rotation_translation(s.lerp(a, t), r.slerp(b, t), p.lerp(c, t));
        }
        write(rt, o, m)?;
    }
    Ok(())
}
pub(super) fn transition(rt: &mut Rt, h: H) -> Result<()> {
    if integer(rt, h, "__transition")? > 0
        && let Some(model) = rig(rt, h)?
    {
        for i in 0..model.joints.len() {
            let o = bone(rt, h, i)?;
            let m = math::matrix(rt, node::absolute(rt, o, true)?)?;
            rt.set_object_member(o, "__from", m);
        }
    }
    Ok(())
}
pub(super) fn skin(
    rt: &Rt,
    h: H,
    model: &Model,
    f: f32,
) -> Result<Arc<[vertex_animation::Triangle]>> {
    let mut pose = model.pose(f);
    if integer(rt, h, "__mode")? == 2 {
        for (i, m) in pose.iter_mut().enumerate() {
            let o = bone(rt, h, i)?;
            *m = node::absolute(rt, o, true)?;
        }
    }
    let mut faces = model.skin(&pose).map_err(err)?;
    for (p, _) in faces.iter_mut().flatten() {
        p[2] = -p[2]
    }
    Ok(faces.into())
}
pub(in crate::irrlicht) fn advance(rt: &mut Rt, h: H) -> Result<()> {
    let f = frame(rt, h)?;
    if let Some(model) = rig(rt, h)? {
        if integer(rt, h, "__mode")? == 1 {
            refresh(rt, h, &model, f as f32)?;
        }
        for i in 0..model.joints.len() {
            let joint = bone(rt, h, i)?;
            if !rt.object_member(joint, "__removed").is_truthy() {
                animator::animate(rt, joint)?;
            }
        }
    }
    if !rt.object_member(h, "__loop").is_truthy() && !rt.object_member(h, "__ended").is_truthy() {
        let speed = rt.object_member(h, "__speed").to_real()?;
        if (speed > 0. && f >= integer(rt, h, "__last")? as f64)
            || (speed < 0. && f <= integer(rt, h, "__first")? as f64)
        {
            rt.set_object_member(h, "__ended", I(1));
            let cb = rt.object_member(h, "__onEnd");
            if let Some(o) = cb.object_handle() {
                if rt.has_object_member(o, "OnAnimationEnd") {
                    rt.call_object_method(o, "OnAnimationEnd", vec![O(h)])?;
                } else if rt.has_object_member(o, "onAnimationEnd") {
                    rt.call_object_method(o, "onAnimationEnd", vec![O(h)])?;
                } else {
                    rt.call_function(cb, vec![O(h)])?;
                }
            }
        }
    }
    Ok(())
}
pub(in crate::irrlicht) fn install(rt: &mut Rt, h: H, m: H) -> Result<()> {
    if let Some(model) = rig(rt, h)? {
        rt.set_object_member(h, "__speed", V::Real(model.fps.into()));
        let pose = model.pose(0.);
        for (i, joint) in model.joints.iter().enumerate() {
            let o = rt.alloc_ordinary_object();
            rt.add_object_class_info(o, "IBoneSceneNode");
            accessors::bind(
                rt,
                o,
                &[
                    ("animationMode", "getAnimationMode", "setAnimationMode"),
                    ("skinningSpace", "getSkinningSpace", "setSkinningSpace"),
                ],
            );
            rt.add_object_class_info(o, "ISceneNode");
            rt.set_object_member(h, format!("__joint{i}"), O(o));
            rt.set_object_member(o, "name", V::String(joint.name.clone()));
            rt.set_object_member(o, "__kind", V::String("bone".into()));
            rt.set_object_member(o, "id", I(-1));
            rt.set_object_member(o, "visible", I(1));
            for k in [
                "positionHint",
                "rotationHint",
                "scaleHint",
                "animationMode",
                "skinningSpace",
            ] {
                rt.set_object_member(o, k, I(0));
            }
            write(rt, o, pose[i])?;
            node::install(rt, o, m, "addEmptySceneNode")?;
            node_methods(rt, o);
            animator::attach(rt, o);
            rt.register_object_native(o, "getBoneIndex", move |_: &mut Rt, _, _| Ok(I(i as i64)));
            let name = joint.name.clone();
            rt.register_object_native(o, "getBoneName", move |_: &mut Rt, _, _| {
                Ok(V::String(name.clone()))
            });
            rt.set_object_member(o, "__actor", O(h));
            rt.register_object_native(
                o,
                "updateAbsolutePositionOfAllChildren",
                move |rt: &mut Rt, _, _| {
                    let actor = field(rt, o, "__actor")?;
                    if let Some(r) = rig(rt, actor)? {
                        for k in 0..r.joints.len() {
                            let b = bone(rt, actor, k)?;
                            rt.call_object_method(b, "updateAbsolutePosition", vec![])?;
                        }
                    }
                    Ok(V::Void)
                },
            );
        }
        for (i, j) in model.joints.iter().enumerate() {
            let parent = match j.parent {
                Some(k) => bone(rt, h, k)?,
                None => h,
            };
            rt.set_object_member(bone(rt, h, i)?, "parent", O(parent));
        }
        rt.set_object_member(h, "__mode", I(1));
    }
    for op in [
        "getJointNode",
        "getJointNode2",
        "getXJointNode",
        "getMS3DJointNode",
        "setJointMode",
        "animateJoints",
        "setTransitionTime",
        "setRenderFromIdentity",
        "setAnimationEndCallback",
    ] {
        rt.register_object_native(h, op, move |rt: &mut Rt, _, a: Vec<V>| {
            if a.is_empty() {
                return Err(TjsError::bad_param_count());
            }
            match op {
                "setAnimationEndCallback" => {
                    rt.set_object_member(h, "__onEnd", a.first().cloned().unwrap_or(V::Null))
                }
                "setRenderFromIdentity" => rt.set_object_member(h, "__identity", I(int(&a, 0, 1)?)),
                "setTransitionTime" => {
                    let sec = a.first().ok_or_else(TjsError::bad_param_count)?.to_real()?;
                    if !sec.is_finite() || sec < 0. {
                        return Err(err("transition duration"));
                    }
                    rt.set_object_member(h, "__transition", I((sec * 1000.) as i64));
                    rt.set_object_member(h, "__mode", I(2));
                }
                "setJointMode" => {
                    let mode = need_int(&a, 0, op)?;
                    if !(0..=2).contains(&mode) {
                        return Err(err("joint mode"));
                    }
                    rt.set_object_member(h, "__mode", I(mode));
                }
                "animateJoints" => {
                    if let Some(model) = rig(rt, h)? {
                        refresh(rt, h, &model, frame(rt, h)? as f32)?;
                        if int(&a, 0, 1)? != 0 {
                            for i in 0..model.joints.len() {
                                let o = bone(rt, h, i)?;
                                rt.call_object_method(o, "updateAbsolutePosition", vec![])?;
                            }
                        }
                    }
                }
                _ => {
                    let Some(model) = rig(rt, h)? else {
                        return Ok(V::Null);
                    };
                    let i = if op == "getJointNode2" {
                        need_int(&a, 0, op)? as usize
                    } else {
                        let key = string(&a, 0, op)?;
                        let Some(i) = model.joints.iter().position(|j| j.name == key) else {
                            return Ok(V::Null);
                        };
                        i
                    };
                    if i >= model.joints.len() {
                        return Ok(V::Null);
                    }
                    return Ok(O(bone(rt, h, i)?));
                }
            }
            Ok(V::Void)
        });
    }
    Ok(())
}
