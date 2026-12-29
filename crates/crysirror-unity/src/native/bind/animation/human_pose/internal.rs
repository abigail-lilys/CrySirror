// SPDX-License-Identifier: MPL-2.0
//! The pose a handler keeps without transforms: seven floats per joint,
//! position then rotation, the root's in world space and the others' local.
use super::*;

#[derive(Default)]
pub(super) struct Body {
    paths: Vec<String>,
    parents: Vec<Option<usize>>,
    local: Vec<(Vec3, Quat)>,
}
impl Body {
    fn new(paths: Vec<String>) -> Self {
        let parents = paths
            .iter()
            .map(|p| {
                // The nearest listed ancestor; the root's own path is empty.
                let mut up = p.as_str();
                while !up.is_empty() {
                    up = up.rsplit_once('/').map_or("", |(parent, _)| parent);
                    if let Some(i) = paths.iter().position(|q| q == up) {
                        return Some(i);
                    }
                }
                None
            })
            .collect();
        let local = vec![(Vec3::ZERO, Quat::IDENTITY); paths.len()];
        Self { paths, parents, local }
    }
    pub(super) fn of_hierarchy(e: &Engine, root: i32) -> R<Self> {
        let nodes = tree(e, root)?;
        let mut body = Self::new(nodes.iter().map(|n| n.2.clone()).collect());
        let w = e.world()?;
        for (i, (tr, ..)) in nodes.iter().enumerate() {
            body.local[i] = if i == 0 { (w.world_position(*tr)?, w.world_rotation(*tr)?) } else { (w.local_position(*tr)?, w.tr(*tr)?.rotation) };
        }
        Ok(body)
    }
    fn find(&self, path: &str) -> Option<usize> {
        self.paths.iter().position(|p| p == path)
    }
    fn world(&self, joint: usize) -> (Vec3, Quat) {
        let (mut p, mut q) = self.local[joint];
        let mut next = self.parents[joint];
        // Each step leads to a shorter path, so this ends.
        while let Some(i) = next {
            let (up, uq) = self.local[i];
            (p, q) = (up + uq * p, uq * q);
            next = self.parents[i];
        }
        (p, q)
    }
}

fn get(e: &Engine, vm: &mut Runtime, this: &Value) -> R<Arc<Handler>> {
    let id = vm.get_field(this.as_object()?, "m_Ptr")?.as_native_int()?;
    e.animators()?.poses.get(&id).cloned().ok_or_else(|| host("disposed HumanPoseHandler"))
}

/// World positions, in body scale, and rotations of the feet and hands in
/// `AvatarIKGoal` order. The managed side applies its own goal offsets.
/// The space of the original's goal positions is not verified.
fn write_goals(e: &Engine, vm: &mut Runtime, a: &[Value], p: &Handler, world: impl Fn(&Handler, i32) -> R<(Vec3, Quat)>) -> R<()> {
    for (index, name) in ["LeftFoot", "RightFoot", "LeftHand", "RightHand"].into_iter().enumerate() {
        let joint = p.joints.iter().find(|j| h::bone_name(j.bone).as_deref() == Some(name));
        let (position, rotation) = joint.map_or(Ok((Vec3::ZERO, Quat::IDENTITY)), |j| world(p, j.tr))?;
        let position = e.layouts.new_vec3(vm, position / p.scale)?;
        let rotation = e.layouts.new_quat(vm, rotation)?;
        vm.write_byref(&ManagedByRef::ArrayElement { array: a[4].as_object()?, index }, position)?;
        vm.write_byref(&ManagedByRef::ArrayElement { array: a[5].as_object()?, index }, rotation)?;
    }
    Ok(())
}
pub(super) fn goals(e: &Engine, vm: &mut Runtime, p: &Handler, a: &[Value]) -> R<()> {
    write_goals(e, vm, a, p, |_, tr| {
        let w = e.world()?;
        Ok((w.world_position(tr)?, w.world_rotation(tr)?))
    })
}

fn body(p: &Handler) -> R<std::sync::MutexGuard<'_, Body>> {
    p.body.lock().map_err(|_| host("human pose lock"))
}

fn human(e: &Engine, vm: &mut Runtime, a: &[Value], set: bool) -> R<Option<Value>> {
    let p = get(e, vm, &a[0])?;
    let hips = p.hips as usize;
    if set {
        let (position, rotation) = (e.layouts.vec3(vm, &a[1])?, e.layouts.quat(vm, &a[2])?);
        let muscles = vm.array_values(&a[3])?.iter().map(f32_arg).collect::<R<Vec<_>>>()?;
        if muscles.len() != h::MUSCLES || !position.is_finite() || !rotation.is_finite() || rotation.length_squared() < 1e-10 || muscles.iter().any(|m| !m.is_finite()) {
            return Err(host("invalid human pose"));
        }
        let mut b = body(&p)?;
        let (up, uq) = b.parents[hips].map_or((Vec3::ZERO, Quat::IDENTITY), |i| b.world(i));
        b.local[hips] = (uq.inverse() * (position * p.scale - up), (uq.inverse() * rotation.normalize()).normalize());
        for j in &p.joints {
            b.local[j.tr as usize].1 = (j.pre * zy(angles(j.bone, &p.limits, &muscles) * j.sign) * j.post.inverse()).normalize();
        }
        return Ok(None);
    }
    let array = a[3].as_object()?;
    if vm.array_values(&a[3])?.len() != h::MUSCLES {
        return Err(host("HumanPose muscle buffer has incorrect length"));
    }
    let mut muscles = [0.; h::MUSCLES];
    let (position, rotation) = {
        let b = body(&p)?;
        for j in &p.joints {
            inverse(j.pre.inverse() * b.local[j.tr as usize].1 * j.post, j.bone, &p.limits, j.sign, &mut muscles);
        }
        b.world(hips)
    };
    e.layouts.put_vec3(vm, &a[1], position / p.scale)?;
    e.layouts.put_quat(vm, &a[2], rotation)?;
    for (index, v) in muscles.into_iter().enumerate() {
        vm.write_byref(&ManagedByRef::ArrayElement { array, index }, Value::F32(v))?;
    }
    if a.len() == 6 {
        write_goals(e, vm, a, &p, |p, joint| Ok(body(p)?.world(joint as usize)))?;
    }
    Ok(None)
}

/// Copy the joints from or to `length` floats at a guest address.
fn avatar(e: &Engine, vm: &mut Runtime, a: &[Value], set: bool) -> R<Option<Value>> {
    let p = get(e, vm, &a[0])?;
    let (address, length) = (a[1].as_native_int()? as usize, a[2].as_i32()?);
    let mut b = body(&p)?;
    if length < 0 || length as usize != b.local.len() * 7 {
        return Err(host(format!("avatar pose of {length} floats for {} joints", b.local.len())));
    }
    if set {
        let bytes = vm.read_native(address, length as usize * 4)?;
        let floats: Vec<f32> = bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        if floats.iter().any(|f| !f.is_finite()) {
            return Err(host("invalid avatar pose"));
        }
        for (joint, f) in b.local.iter_mut().zip(floats.chunks_exact(7)) {
            let q = Quat::from_slice(&f[3..]);
            *joint = (Vec3::from_slice(f), if q.length_squared() < 1e-10 { Quat::IDENTITY } else { q.normalize() });
        }
    } else {
        let bytes: Vec<u8> = b.local.iter().flat_map(|(p, q)| p.to_array().into_iter().chain(q.to_array())).flat_map(f32::to_le_bytes).collect();
        vm.write_native(address, &bytes)?;
    }
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, POSE, &["Internal_CreateFromJointPaths"], 2, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (f, _) = props::component_fields(e, id)?;
        let mut paths = Vec::new();
        for path in vm.array_values(&a[1])? {
            paths.push(text(vm, &path)?);
        }
        let b = Body::new(paths);
        let mut p = rig(&f, None, |path| b.find(path).map(|i| i as i32), |_| Ok(Quat::IDENTITY))?;
        let mut b = b;
        // Until a pose is set, joints rest where every muscle is zero.
        for j in &p.joints {
            b.local[j.tr as usize].1 = (j.pre * j.post.inverse()).normalize();
        }
        p.body = std::sync::Mutex::new(b);
        let mut reg = e.animators()?;
        reg.next_pose = reg.next_pose.checked_add(1).ok_or_else(|| host("pose handle overflow"))?;
        let key = reg.next_pose;
        reg.poses.insert(key, Arc::new(p));
        Ok(Some(Value::NativeInt(key)))
    });
    on(vm, e, POSE, &["GetInternalHumanPose"], 3, false, |e, vm, a| human(e, vm, a, false));
    on(vm, e, POSE, &["GetInternalHumanPose"], 5, false, |e, vm, a| human(e, vm, a, false));
    on(vm, e, POSE, &["SetInternalHumanPose"], 3, false, |e, vm, a| human(e, vm, a, true));
    on(vm, e, POSE, &["GetInternalAvatarPose"], 2, false, |e, vm, a| avatar(e, vm, a, false));
    on(vm, e, POSE, &["SetInternalAvatarPose"], 2, false, |e, vm, a| avatar(e, vm, a, true));
}
