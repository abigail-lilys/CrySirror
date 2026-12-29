// SPDX-License-Identifier: MPL-2.0
//! PhysicsUserData is an inline value, not a GC pointer. Keep its exact
//! managed image (including EntityId and later Vector3Int) on each handle.
//! The public and owner slots have independent lifetimes from the caller.
use super::*;
use std::sync::Arc;

pub(super) fn slots<'a>(s: &'a mut State, kind: &str, id: u64) -> Option<&'a mut Slots> {
    Some(match kind {
        "World" => &mut s.worlds.get_mut(&(id as u32))?.slots,
        "Body" => &mut s.bodies.get_mut(&id)?.slots,
        "Shape" => &mut s.shapes.objects.get_mut(&id)?.slots,
        "Joint" => &mut s.joints.objects.get_mut(&id)?.slots,
        "Chain" => &mut s.shapes.chains.get_mut(&id)?.slots,
        _ => unreachable!(),
    })
}
fn stride(api: Api, e: &Engine, vm: &mut Runtime) -> R<usize> {
    let ty = e.managed_type(vm, &api.name("PhysicsUserData"))?;
    vm.unmanaged_size(&ty)?
        .filter(|n| (1..=256).contains(n))
        .ok_or_else(|| host("invalid PhysicsUserData layout"))
}
impl Slots {
    fn write(&mut self, key: Option<i32>, value: Arc<[u8]>) {
        if key.is_none_or(|k| self.owner_key == k) {
            self.data[key.is_some() as usize] = Some(value);
        } else {
            log::warn!("unity: rejected physics owner data with mismatched owner key");
        }
    }
}
fn properties(vm: &mut Runtime, e: &Shared, api: Api, kind: &'static str, owner: bool) {
    let field = if owner { "OwnerUserData" } else { "UserData" };
    for write in [false, true] {
        let op = if write { "Set" } else { "Get" };
        api.bind(
            vm,
            e,
            &format!("Physics{kind}_{op}{field}_Injected"),
            2 + usize::from(owner && write),
            move |e, vm, a| {
                let id = if kind == "World" {
                    world_id(vm, &a[0])? as u64
                } else {
                    body_id(vm, &a[0])?
                };
                let n = stride(api, e, vm)?;
                let mut g = store(e)?;
                let slots = slots(&mut g.dynamics, kind, id)
                    .ok_or_else(|| host("invalid physics user data handle"))?;
                if write {
                    let value = image(vm, &a[1])?;
                    if value.len() != n {
                        return Err(host("invalid physics user data size"));
                    }
                    let key = if owner { Some(a[2].as_i32()?) } else { None };
                    slots.write(key, value.into());
                    Ok(None)
                } else {
                    let bytes = slots.data[owner as usize]
                        .as_deref()
                        .unwrap_or(&[0; 256][..n]);
                    api.out(e, vm, "PhysicsUserData", bytes, &a[1])
                }
            },
        );
    }
    if !matches!(kind, "Body" | "Shape" | "Joint") {
        return;
    }
    for all in [false, true] {
        let suffix = if all { "All" } else { "" };
        api.bind(
            vm,
            e,
            &format!("Physics{kind}_Set{field}Span{suffix}_Injected"),
            2 + usize::from(owner),
            move |e, vm, a| {
                let ids = batch::records(vm, &a[0], 8)?;
                let n = stride(api, e, vm)?;
                let rows = if all {
                    image(vm, &a[1])?
                } else {
                    batch::records(vm, &a[1], n)?
                };
                if rows.len() != n * if all { 1 } else { ids.len() / 8 } {
                    return Err(host("physics user data length mismatch"));
                }
                let key = if owner { Some(a[2].as_i32()?) } else { None };
                let common = all.then(|| Arc::<[u8]>::from(rows.as_slice()));
                let mut g = store(e)?;
                let mut invalid = 0;
                for (i, row) in ids.chunks_exact(8).enumerate() {
                    let id = u64::from_le_bytes(row.try_into().unwrap());
                    if let Some(dest) = slots(&mut g.dynamics, kind, id) {
                        let data = common
                            .clone()
                            .unwrap_or_else(|| Arc::from(&rows[i * n..(i + 1) * n]));
                        dest.write(key, data);
                    } else {
                        invalid += 1;
                    }
                }
                if owner {
                    Ok(None)
                } else {
                    Ok(Some(Value::I32(invalid)))
                }
            },
        );
    }
}
// 6000.7 Linux 0x16a3eb0 traverses bodies, each body's shapes and then
// joints. A body contributes its explicit transformObject, not its owner.
// Shape and joint owners contribute their Component's Transform. The native
// set suppresses duplicates but the array preserves first occurrence.
fn owned_transforms(e: &Engine, vm: &mut Runtime, args: &[Value]) -> R<Option<Value>> {
    let world = world_id(vm, &args[0])?;
    let ptr = args[1].as_native_int()? as usize;
    let mut objects = Vec::new();
    {
        let g = store(e)?;
        let d = &g.dynamics;
        let mut bodies: Vec<_> = d.bodies.iter().filter(|(_, b)| b.world == world).collect();
        bodies.sort_unstable_by_key(|(id, _)| **id as u32);
        for (_, b) in bodies {
            objects.push(b.transform_object);
            for key in &b.shapes {
                if let Some(shape) = d.shapes.objects.get(key) {
                    objects.push(shape.slots.owner_id);
                }
            }
        }
        for joint in d.joints.objects.values().filter(|j| j.world == world) {
            objects.push(joint.slots.owner_id);
        }
    }
    let mut result = Vec::new();
    {
        let scene = e.world()?;
        let mut seen = std::collections::HashSet::new();
        for id in objects {
            let Ok(go) = scene.owner(id) else { continue };
            if go != id
                && let Ok(tr) = scene.transform_of(go)
                && seen.insert(tr)
            {
                result.push(Some(tr));
            }
        }
    }
    crate::native::bind::jobs::populate_transforms(e, vm, ptr, result)?;
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    if e.since(6000, 7) {
        api.bind(
            vm,
            e,
            "PhysicsWorld_GetOwnedTransforms_Injected",
            2,
            owned_transforms,
        );
    }
    api.bind(
        vm,
        e,
        "PhysicsWorld_CreateOwnerKey_Injected",
        1,
        move |e, _, a| Ok(Some(Value::I32(owner_key(owner_id(e, &a[0])?)))),
    );
    for kind in ["World", "Body", "Shape", "Chain", "Joint"] {
        ownership(vm, e, api, kind);
        for owner in [false, true] {
            properties(vm, e, api, kind, owner);
        }
    }
    api.bind(
        vm,
        e,
        "PhysicsWorld_GetBodyUpdateEvents_Injected",
        2,
        move |e, vm, a| {
            let id = world_id(vm, &a[0])?;
            let updates = store(e)?.dynamics.world(id)?.updates.clone();
            events::write_records(api, e, vm, &Value::I32(2), &a[1], updates, |ev, vm| {
                ev.value(api, e, vm)
            })
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsWorld_GetBodyUpdateUserData_Injected",
        4,
        move |e, vm, a| {
            let id = world_id(vm, &a[0])?;
            let which = bool_arg(&a[1])? as usize;
            let n = stride(api, e, vm)?;
            let bytes = {
                let g = store(e)?;
                let s = &g.dynamics;
                let w = s
                    .worlds
                    .get(&id)
                    .ok_or_else(|| host("invalid physics world"))?;
                let mut out = Vec::with_capacity(w.updates.len() * n);
                for update in &w.updates {
                    if let Some(v) = s
                        .bodies
                        .get(&update.id)
                        .and_then(|b| b.slots.data[which].as_deref())
                    {
                        out.extend_from_slice(v);
                    } else {
                        out.resize(out.len() + n, 0);
                    }
                }
                out
            };
            api.buffer(e, vm, &a[2], &a[3], &bytes, n)
        },
    );
}

// A Unity object argument contains a borrowed instance identifier, whereas
// the return value goes through the player's managed handle unmarshaller.
// A physics owner does not keep the Unity object alive.
fn owner_id(e: &Engine, v: &Value) -> R<i32> {
    let id = i32::try_from(v.as_native_int()?).map_err(|_| host("invalid physics owner"))?;
    if id != 0 {
        e.world()?.obj(id)?;
    }
    Ok(id)
}

// Linux 6000.7 PhysicsWorld_CreateOwnerKey 0x16b35e0 mixes the owner's
// EntityId, including the zero ID when no owner object is supplied.
fn owner_key(id: i32) -> i32 {
    let hi = ((id as u64).wrapping_mul(0x9e3779b97f4a7c15) >> 32) as u32;
    ((hi ^ (hi >> 16)).wrapping_add(0xb5b7ea43) ^ 0xf36a972b) as i32
}
fn handle_id(vm: &mut Runtime, kind: &str, arg: &Value) -> R<u64> {
    if kind == "World" {
        Ok(world_id(vm, arg)? as u64)
    } else {
        body_id(vm, arg)
    }
}
fn ownership(vm: &mut Runtime, e: &Shared, api: Api, kind: &'static str) {
    let span = e.since(6000, 5);
    api.bind(
        vm,
        e,
        &format!("Physics{kind}_SetOwner_Injected"),
        if span { 3 } else { 2 },
        move |e, vm, a| {
            let owner = owner_id(e, &a[1])?;
            let key = if span {
                a[2].as_i32()?
            } else {
                owner_key(owner)
            };
            let mut g = store(e)?;
            let mut assign = |id: u64| {
                if kind == "World" && id == DEFAULT_WORLD as u64 {
                    log::warn!("unity: the default physics world cannot be owned");
                    return false;
                }
                let Some(slot) = slots(&mut g.dynamics, kind, id) else {
                    return false;
                };
                if slot.owner_key != 0 {
                    log::warn!("unity: physics owner already assigned");
                    return false;
                }
                slot.owner_id = owner;
                slot.owner_key = key;
                true
            };
            if span {
                let stride = if kind == "World" { 4 } else { 8 };
                let ids = batch::records(vm, &a[0], stride)?;
                for row in ids.chunks_exact(stride) {
                    assign(if stride == 4 {
                        u32::from_le_bytes(row.try_into().unwrap()) as u64
                    } else {
                        u64::from_le_bytes(row.try_into().unwrap())
                    });
                }
                Ok(None)
            } else {
                let set = assign(handle_id(vm, kind, &a[0])?);
                Ok(Some(Value::I32(if set { key } else { 0 })))
            }
        },
    );
    for op in ["IsOwned", "GetOwner"] {
        api.bind(
            vm,
            e,
            &format!("Physics{kind}_{op}_Injected"),
            1,
            move |e, vm, a| {
                let id = handle_id(vm, kind, &a[0])?;
                let owner = {
                    let mut g = store(e)?;
                    let s = slots(&mut g.dynamics, kind, id)
                        .ok_or_else(|| host("invalid physics owner handle"))?;
                    if op == "IsOwned" {
                        return Ok(boolean(s.owner_key != 0));
                    }
                    s.owner_id
                };
                let mut world = e.world()?;
                let raw = if owner == 0 || world.obj(owner).is_err() {
                    0
                } else {
                    world.marshal_handle(vm, owner)?
                };
                Ok(Some(Value::NativeInt(raw)))
            },
        );
    }
}
