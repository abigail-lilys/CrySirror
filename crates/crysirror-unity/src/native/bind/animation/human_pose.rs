// SPDX-License-Identifier: MPL-2.0
//! Transform-backed humanoid handlers. Axes are in native HumanTrait order;
//! public HumanBodyBones indices have already been converted in managed IL.
use super::*;
use crate::{
    humanoid as h,
    managed::{Fields, Value as F},
    native::bind::{material, physics::member},
};
use crysirror_dotnet::clr::value::ManagedByRef;
use glam::{EulerRot, Quat, Vec3};
mod builder2017;
mod internal;
pub(super) mod lifetime2017;
const POSE: &str = "UnityEngine.HumanPoseHandler";
struct Joint {
    bone: usize,
    tr: i32,
    pre: Quat,
    post: Quat,
    sign: Vec3,
}
pub(super) struct Handler {
    hips: i32,
    scale: f32,
    joints: Vec<Joint>,
    limits: Vec<(f32, f32)>,
    /// Built from a transform hierarchy, which the pose calls then drive.
    bound: bool,
    /// The pose of the internal calls, independent of any transform.
    body: std::sync::Mutex<internal::Body>,
}
fn vec_field(f: &Fields, name: &str) -> Vec3 {
    f.components(name)
        .filter(|v| v.len() >= 3)
        .map_or(Vec3::ONE, |v| {
            Vec3::from_array(Vec3::from_slice(&v).to_array().map(|x| if x < 0. { -1. } else { 1. }))
        })
}
fn limit(f: &Fields, m: usize) -> (f32, f32) {
    props::floats(props::field(f, &format!("crysirror.muscleLimit{m}")), 2)
        .map_or_else(|| h::muscle_limits(m), |v| (v[0], v[1]))
}
fn angles(bone: usize, limits: &[(f32, f32)], values: &[f32]) -> Vec3 {
    let mut a = Vec3::ZERO;
    for axis in 0..3 {
        if let Some(m) = h::muscle_from_bone(bone, axis) {
            let (lo, hi) = limits[m];
            let x = values[m];
            a[axis] = (x.abs() * if x < 0. { lo } else { hi }).to_radians();
        }
    }
    a
}
fn zy(v: Vec3) -> Quat {
    Quat::from_euler(EulerRot::ZYX, v.z, v.y, v.x)
}
fn inverse(q: Quat, bone: usize, limits: &[(f32, f32)], sign: Vec3, out: &mut [f32]) {
    let (z, y, x) = q.to_euler(EulerRot::ZYX);
    for (axis, v) in [x, y, z].into_iter().enumerate() {
        if let Some(m) = h::muscle_from_bone(bone, axis) {
            let v = v.to_degrees() * sign[axis];
            let (lo, hi) = limits[m];
            let range = if v < 0. { -lo } else { hi };
            out[m] = if range.abs() > 1e-6 { v / range } else { 0. };
        }
    }
}
fn handler(e: &Engine, id: i32, root: i32) -> R<Handler> {
    let (f, _) = props::component_fields(e, id)?;
    let body = internal::Body::of_hierarchy(e, root)?;
    let w = e.world()?;
    rig(&f, Some(body), |p| w.find_child(root, p), |tr| Ok(w.tr(tr)?.rotation))
}
fn rig(f: &Fields, bound: Option<internal::Body>, find: impl Fn(&str) -> Option<i32>, rest: impl Fn(i32) -> R<Quat>) -> R<Handler> {
    let mut hips = None;
    let mut joints = vec![];
    for bone in 0..h::BONES {
        let Some(tr) = runtime_state::bone_path(f, bone).and_then(|p| find(&p))
        else {
            if h::required(bone) {
                return Err(host(format!("required human bone {bone} not found")));
            }
            continue;
        };
        if bone == 0 {
            hips = Some(tr);
            continue;
        }
        let axes = avatar::axes(f, bone).unwrap_or_default();
        let pre = if axes.get("m_PreQ").is_some() {
            avatar::quat(&axes, "m_PreQ")
        } else {
            rest(tr)?
        };
        joints.push(Joint {
            bone,
            tr,
            pre,
            post: avatar::quat(&axes, "m_PostQ"),
            sign: vec_field(&axes, "m_Sgn"),
        });
    }
    let scale = props::num(props::field(f, "m_Avatar.m_Human.data.m_Scale")).unwrap_or(1.) as f32;
    if scale <= 0. || !scale.is_finite() {
        return Err(host("invalid avatar human scale"));
    }
    Ok(Handler {
        hips: hips.ok_or_else(|| host("avatar has no hips"))?,
        scale,
        joints,
        limits: (0..h::MUSCLES).map(|m| limit(f, m)).collect(),
        bound: bound.is_some(),
        body: std::sync::Mutex::new(bound.unwrap_or_default()),
    })
}
fn pose(e: &Engine, vm: &mut Runtime, a: &[Value], set: bool) -> R<Option<Value>> {
    let id = vm.get_field(a[0].as_object()?, "m_Ptr")?.as_native_int()?;
    let p = e
        .animators()?
        .poses
        .get(&id)
        .cloned()
        .ok_or_else(|| host("disposed HumanPoseHandler"))?;
    if !p.bound {
        return Err(host("HumanPoseHandler of joint paths has no transforms; use its internal pose"));
    }
    let array = a[3].as_object()?;
    let data = vm.array_values(&a[3])?;
    if data.len() != h::MUSCLES {
        return Err(host("HumanPose muscle buffer has incorrect length"));
    }
    if !set && a.len() == 6 {
        internal::goals(e, vm, &p, a)?;
    }
    let mut w = e.world()?;
    for j in &p.joints {
        w.tr(j.tr)?;
    }
    if set {
        let pos = e.layouts.vec3(vm, &a[1])?;
        let q = e.layouts.quat(vm, &a[2])?;
        let m = data.iter().map(f32_arg).collect::<R<Vec<_>>>()?;
        if !pos.is_finite()
            || !q.is_finite()
            || q.length_squared() < 1e-10
            || m.iter().any(|x| !x.is_finite())
        {
            return Err(host("invalid human pose"));
        }
        w.set_world_position(p.hips, pos * p.scale)?;
        w.set_world_rotation(p.hips, q.normalize())?;
        for j in &p.joints {
            w.tr_mut(j.tr)?.rotation =
                (j.pre * zy(angles(j.bone, &p.limits, &m) * j.sign) * j.post.inverse()).normalize();
            w.mark_animated(j.tr, 2);
        }
    } else {
        e.layouts
            .put_vec3(vm, &a[1], w.world_position(p.hips)? / p.scale)?;
        e.layouts.put_quat(vm, &a[2], w.world_rotation(p.hips)?)?;
        let mut m = [0.; h::MUSCLES];
        for j in &p.joints {
            inverse(
                j.pre.inverse() * w.tr(j.tr)?.rotation * j.post,
                j.bone,
                &p.limits,
                j.sign,
                &mut m,
            )
        }
        for (index, v) in m.into_iter().enumerate() {
            vm.write_byref(&ManagedByRef::ArrayElement { array, index }, Value::F32(v))?
        }
    }
    Ok(None)
}
fn tree(e: &Engine, root: i32) -> R<Vec<(i32, String, String)>> {
    let w = e.world()?;
    let mut list = vec![];
    let mut todo = vec![(root, String::new())];
    while let Some((id, path)) = todo.pop() {
        let t = w.tr(id)?;
        for &c in t.children.iter().rev() {
            let n = &w.obj(w.tr(c)?.go)?.name;
            todo.push((
                c,
                if path.is_empty() {
                    n.clone()
                } else {
                    format!("{path}/{n}")
                },
            ))
        }
        list.push((id, w.obj(t.go)?.name.clone(), path));
    }
    Ok(list)
}
fn build(e: &Engine, vm: &mut Runtime, a: &[Value], human: bool) -> R<Option<Value>> {
    let go = e.world()?.id(&a[0])?;
    let root = e.world()?.transform_of(go)?;
    let nodes = tree(e, root)?;
    let mut f = Fields::default();
    let mut valid = true;
    let mut ids = vec![];
    let mut tos = vec![];
    for (_, _, path) in &nodes {
        let key = F::Int(crc32(path) as i64);
        ids.push(key.clone());
        tos.push(F::Struct(Fields(vec![
            ("first".into(), key),
            ("second".into(), F::String(path.clone())),
        ])));
    }
    props::set_field(&mut f, "m_TOS", F::Array(tos));
    props::set_field(&mut f, "m_Avatar.m_AvatarSkeleton.data.m_ID", F::Array(ids));
    if human {
        let mut table = vec![F::Int(-1); h::BONES];
        let mut seen = std::collections::HashSet::new();
        let mut skeleton = vec![];
        let mut axes = vec![];
        let mut links = vec![];
        let mut rest = HashMap::new();
        let sk = member(vm, &a[1], "skeleton")?;
        if !sk.is_null() {
            for entry in vm.array_values(&sk)? {
                let name = text(vm, &member(vm, &entry, "name")?)?;
                let rotation = e.layouts.quat(vm, &member(vm, &entry, "rotation")?)?;
                rest.insert(name, rotation);
            }
        }
        for entry in vm.array_values(&member(vm, &a[1], "human")?)? {
            let name = text(vm, &member(vm, &entry, "m_BoneName")?)?;
            let role = text(vm, &member(vm, &entry, "m_HumanName")?)?;
            let Some(b) = (0..h::BONES).find(|&b| h::bone_name(b).as_deref() == Some(&role)) else {
                valid = false;
                continue;
            };
            let Some(idx) = nodes.iter().position(|(_, n, _)| n == &name) else {
                valid = false;
                continue;
            };
            valid &= seen.insert(idx) && matches!(table[b], F::Int(-1));
            let ni = skeleton.len() as i64;
            table[b] = F::Int(ni);
            links.push(F::Int(idx as i64));
            skeleton.push(F::Struct(Fields(vec![("m_AxesId".into(), F::Int(ni))])));
            let w = e.world()?;
            let tr = w.tr(nodes[idx].0)?;
            let rot = rest.get(&name).copied().unwrap_or(tr.rotation);
            let length = tr
                .children
                .first()
                .and_then(|&t| w.local_position(t).ok())
                .map_or(0., |v| v.length());
            axes.push(F::Struct(Fields(vec![
                ("m_PreQ".into(), F::Floats(rot.to_array().into())),
                ("m_Length".into(), F::Float(length as f64)),
                ("m_Sgn".into(), F::Floats(vec![1.; 3])),
            ])));
            let lim = member(vm, &entry, "limit")?;
            if member(vm, &lim, "m_UseDefaultValues")?.as_i32()? == 0 {
                let min = e.layouts.vec3(vm, &member(vm, &lim, "m_Min")?)?;
                let max = e.layouts.vec3(vm, &member(vm, &lim, "m_Max")?)?;
                for axis in 0..3 {
                    if let Some(m) = h::muscle_from_bone(b, axis) {
                        props::set_field(
                            &mut f,
                            &format!("crysirror.muscleLimit{m}"),
                            F::Floats(vec![min[axis], max[axis]]),
                        );
                    }
                }
            }
            if b == 0 {
                let height = (w.world_position(nodes[idx].0)? - w.world_position(root)?).length();
                if height > 0. {
                    props::set_field(
                        &mut f,
                        "m_Avatar.m_Human.data.m_Scale",
                        F::Float(height as f64),
                    );
                }
            }
        }
        valid &= (0..h::BONES).all(|b| !h::required(b) || !matches!(table[b], F::Int(-1)));
        props::set_field(
            &mut f,
            "m_Avatar.m_Human.data.m_HumanBoneIndex",
            F::Array(table),
        );
        props::set_field(
            &mut f,
            "m_Avatar.m_HumanSkeletonIndexArray",
            F::Array(links),
        );
        props::set_field(
            &mut f,
            "m_Avatar.m_Human.data.m_Skeleton.data.m_Node",
            F::Array(skeleton),
        );
        props::set_field(
            &mut f,
            "m_Avatar.m_Human.data.m_Skeleton.data.m_AxesArray",
            F::Array(axes),
        );
    } else {
        let name = if a[1].is_null() {
            String::new()
        } else {
            text(vm, &a[1])?
        };
        let motion = nodes
            .iter()
            .position(|(_, n, path)| path == &name || n == &name);
        valid = motion.is_some();
        if let Some(i) = motion {
            props::set_field(&mut f, "m_Avatar.m_RootMotionBoneIndex", F::Int(i as i64));
        }
    }
    if !valid {
        f.0.retain(|(name, _)| name != "m_Avatar");
    }
    // The built avatar keeps the description it was built from (35ADB0
    // reads it back through Avatar.humanDescription).
    if human {
        let desc = avatar::description_fields(e, vm, &a[1])?;
        props::set_field(&mut f, "m_HumanDescription", F::Struct(desc));
    }
    let obj = vm.new_object(&e.managed_type(vm, "UnityEngine.Avatar")?)?;
    material::new_asset(e, vm, obj, 90, &nodes[0].1, f)?;
    Ok(Some(Value::Object(obj)))
}
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    lifetime2017::install(vm, e);
    builder2017::install(vm, e);
    on(vm, e, POSE, &["Internal_Create", "Internal_CreateFromRoot"], 2, true, |e, _, a| {
        let (id, root) = {
            let w = e.world()?;
            (w.id(&a[0])?, w.id(&a[1])?)
        };
        let handler = handler(e, id, root)?;
        let mut reg = e.animators()?;
        reg.next_pose = reg
            .next_pose
            .checked_add(1)
            .ok_or_else(|| host("pose handle overflow"))?;
        let key = reg.next_pose;
        reg.poses.insert(key, Arc::new(handler));
        Ok(Some(Value::NativeInt(key)))
    });
    on(vm, e, POSE, &["Internal_Destroy"], 1, true, |e, _, a| {
        let ptr = a[0].as_native_int()?;
        e.animators()?
            .poses
            .remove(&ptr)
            .ok_or_else(|| host("stale pose handle"))?;
        Ok(None)
    });
    for (name, set) in [("GetHumanPose", false), ("SetHumanPose", true)] {
        on(vm, e, POSE, &[name], 3, false, move |e, vm, a| {
            pose(e, vm, a, set)
        });
    }
    // 6000.3 also returns the four IK goals.
    on(vm, e, POSE, &["GetHumanPose"], 5, false, |e, vm, a| pose(e, vm, a, false));
    internal::install(vm, e);
    for (name, human) in [
        ("BuildHumanAvatarInternal_Injected", true),
        ("INTERNAL_CALL_BuildHumanAvatar", true),
        ("BuildHumanAvatar", true),
        ("BuildGenericAvatar", false),
    ] {
        on(
            vm,
            e,
            "UnityEngine.AvatarBuilder",
            &[name],
            2,
            true,
            move |e, vm, a| build(e, vm, a, human),
        );
    }
    for (name, post) in [
        ("Internal_GetZYPostQ_Injected", true),
        ("Internal_GetZYRoll_Injected", false),
    ] {
        on(
            vm,
            e,
            "UnityEngine.Avatar",
            &[name],
            if post { 4 } else { 3 },
            false,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let (f, _) = props::component_fields(e, id)?;
                let b = a[1].as_i32()? as usize;
                let axes =
                    avatar::axes(&f, b).ok_or_else(|| host("avatar bone has no rotation axes"))?;
                let q = if post {
                    let parent = e.layouts.quat(vm, &a[2])?;
                    let child = e.layouts.quat(vm, &a[3])?;
                    let pre = parent * avatar::quat(&axes, "m_PreQ");
                    let delta = pre.inverse() * child * avatar::quat(&axes, "m_PostQ");
                    let (z, y, _) = delta.to_euler(EulerRot::ZYX);
                    pre * zy(Vec3::new(0., y, z))
                } else {
                    let uvw = e.layouts.vec3(vm, &a[2])? * vec_field(&axes, "m_Sgn");
                    zy(uvw) * avatar::quat(&axes, "m_PostQ").inverse()
                };
                e.layouts.put_quat(vm, a.last().unwrap(), q)?;
                Ok(None)
            },
        );
    }
    for (name, optimize) in [
        ("OptimizeTransformHierarchy", true),
        ("DeoptimizeTransformHierarchy", false),
    ] {
        on(
            vm,
            e,
            "UnityEngine.AnimatorUtility",
            &[name],
            if optimize { 2 } else { 1 },
            true,
            move |e, vm, a| {
                let (root, anim) = {
                    let w = e.world()?;
                    let go = w.id(&a[0])?;
                    (
                        w.transform_of(go)?,
                        w.go(go)?
                            .components
                            .iter()
                            .copied()
                            .find(|&i| w.objects.get(&i).is_some_and(|o| o.class == 95))
                            .ok_or_else(|| host("Animator required for hierarchy optimization"))?,
                    )
                };
                let mut keep = std::collections::HashSet::new();
                if optimize && !a[1].is_null() {
                    for v in vm.array_values(&a[1])? {
                        keep.insert(text(vm, &v)?);
                    }
                }
                let list = tree(e, root)?;
                {
                    let mut w = e.world()?;
                    w.hidden_bones.retain(|_, r| *r != root);
                    if optimize {
                        for (id, name, path) in list.into_iter().skip(1) {
                            if keep.contains(&name)
                                || keep.contains(&path)
                                || w.go(w.tr(id)?.go)?.components.len() > 1
                            {
                                continue;
                            }
                            w.hidden_bones.insert(id, root);
                        }
                        let mut visible = vec![];
                        for (&tr, &owner) in &w.hidden_bones {
                            if owner == root
                                && w.tr(tr)?
                                    .children
                                    .iter()
                                    .any(|t| !w.hidden_bones.contains_key(t))
                            {
                                visible.push(tr)
                            }
                        }
                        while let Some(t) = visible.pop() {
                            if w.hidden_bones.remove(&t).is_some() {
                                if let Some(parent) = w
                                    .tr(t)?
                                    .parent
                                    .filter(|p| w.hidden_bones.get(p) == Some(&root))
                                {
                                    visible.push(parent)
                                }
                            }
                        }
                    }
                }
                props::update_fields(e, anim, |f| {
                    props::set_field(f, "m_HasTransformHierarchy", F::Bool(!optimize))
                })?;
                Ok(None)
            },
        );
    }
}
#[test]
fn asymmetric_muscle_and_axis_sign() {
    let mut m = [0.; h::MUSCLES];
    let mut out = m;
    let mut limits = vec![(-20., 50.); h::MUSCLES];
    let b = 7;
    let sign = Vec3::new(-1., 1., -1.);
    for i in 0..3 {
        let j = h::muscle_from_bone(b, i).unwrap();
        m[j] = [0.4, -0.7, 0.2][i];
        limits[j].0 -= i as f32;
    }
    inverse(
        zy(angles(b, &limits, &m) * sign),
        b,
        &limits,
        sign,
        &mut out,
    );
    assert!(m.iter().zip(out).all(|(a, b)| (a - b).abs() < 1e-5));
}
