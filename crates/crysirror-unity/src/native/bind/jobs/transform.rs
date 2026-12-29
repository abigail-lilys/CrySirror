// SPDX-License-Identifier: MPL-2.0
//! TransformAccess reads and writes the same scene transforms as the ordinary
//! Transform bindings while the registered producer owns its sorted range.
use super::{Shared, on, schedule::transform_id};
use crysirror_dotnet::clr::Runtime;

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    // 6000.7 declares the unchecked form as a type with the same fields.
    for owner in ["UnityEngine.Jobs.TransformAccess", "UnityEngine.Jobs.UnsafeTransformAccess"] {
        accessors(vm, e, owner);
    }
}

fn accessors(vm: &mut Runtime, e: &Shared, owner: &str) {
    for name in ["GetPosition", "GetLocalPosition", "GetLocalScale"] {
        on(vm, e, owner, &[name], 2, true, move |e, vm, a| {
            let id = transform_id(e, vm, &a[0])?;
            let w = e.world()?;
            let v = match name {
                "GetPosition" => w.world_position(id)?,
                "GetLocalPosition" => w.local_position(id)?,
                _ => w.tr(id)?.scale,
            };
            e.layouts.put_vec3(vm, &a[1], v)?;
            Ok(None)
        });
    }
    for name in ["SetPosition", "SetLocalPosition", "SetLocalScale"] {
        on(vm, e, owner, &[name], 2, true, move |e, vm, a| {
            let id = transform_id(e, vm, &a[0])?;
            let v = e.layouts.vec3(vm, &a[1])?;
            let mut w = e.world()?;
            match name {
                "SetPosition" => w.set_world_position(id, v)?,
                "SetLocalPosition" => w.set_local_position(id, v)?,
                _ => {
                    w.tr_mut(id)?.scale = v;
                    w.mark_scale_changed(id);
                }
            }
            Ok(None)
        });
    }
    for (name, local) in [("GetRotation", false), ("GetLocalRotation", true)] {
        on(vm, e, owner, &[name], 2, true, move |e, vm, a| {
            let id = transform_id(e, vm, &a[0])?;
            let w = e.world()?;
            let q = if local {
                w.tr(id)?.rotation
            } else {
                w.world_rotation(id)?
            };
            e.layouts.put_quat(vm, &a[1], q)?;
            Ok(None)
        });
    }
    for (name, local) in [("SetRotation", false), ("SetLocalRotation", true)] {
        on(vm, e, owner, &[name], 2, true, move |e, vm, a| {
            let id = transform_id(e, vm, &a[0])?;
            let q = e.layouts.quat(vm, &a[1])?;
            let mut w = e.world()?;
            if local {
                w.tr_mut(id)?.rotation = q.normalize();
                w.mark_rotation_changed(id);
            } else {
                w.set_world_rotation(id, q)?;
            }
            Ok(None)
        });
    }
    for (get, set, local) in [
        ("GetPositionAndRotation_Internal", "SetPositionAndRotation_Internal", false),
        ("GetWorldPositionAndRotation_Internal", "SetWorldPositionAndRotation_Internal", false),
        ("GetLocalPositionAndRotation_Internal", "SetLocalPositionAndRotation_Internal", true),
    ] {
        on(vm, e, owner, &[get], 3, true, move |e, vm, a| {
            let id = transform_id(e, vm, &a[0])?;
            let (p, q) = {
                let w = e.world()?;
                if local { (w.local_position(id)?, w.tr(id)?.rotation) } else { (w.world_position(id)?, w.world_rotation(id)?) }
            };
            e.layouts.put_vec3(vm, &a[1], p)?;
            e.layouts.put_quat(vm, &a[2], q)?;
            Ok(None)
        });
        on(vm, e, owner, &[set], 3, true, move |e, vm, a| {
            let id = transform_id(e, vm, &a[0])?;
            let (p, q) = (e.layouts.vec3(vm, &a[1])?, e.layouts.quat(vm, &a[2])?);
            let mut w = e.world()?;
            if local {
                w.set_local_position(id, p)?;
                w.tr_mut(id)?.rotation = q.normalize();
                w.mark_rotation_changed(id);
            } else {
                w.set_world_position(id, p)?;
                w.set_world_rotation(id, q)?;
            }
            Ok(None)
        });
    }
    for (name, inverse) in [
        ("GetLocalToWorldMatrix", false),
        ("GetWorldToLocalMatrix", true),
    ] {
        on(vm, e, owner, &[name], 2, true, move |e, vm, a| {
            let id = transform_id(e, vm, &a[0])?;
            let m = e.world()?.world_matrix(id)?;
            e.layouts
                .put_mat4(vm, &a[1], if inverse { m.inverse() } else { m })?;
            Ok(None)
        });
    }
}
