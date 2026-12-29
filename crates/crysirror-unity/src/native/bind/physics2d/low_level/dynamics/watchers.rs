// SPDX-License-Identifier: MPL-2.0
//! The managed PhysicsTransformWatcher owns subscription sets and dispatch.
//! Track only the union of changes since registration or the last check.
use super::*;
use crate::native::bind::entity_ids;

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    for (method, add) in [
        ("PhysicsCore2D_RegisterTransformWatcher_Injected", true),
        ("PhysicsCore2D_UnregisterTransformWatcher_Injected", false),
    ] {
        api.bind(vm, e, method, 1, move |e, _, a| {
            let id =
                i32::try_from(a[0].as_native_int()?).map_err(|_| host("invalid transform id"))?;
            let mut w = e.world()?;
            if add {
                w.tr(id)?;
                w.transform_watchers.entry(id).or_default();
            } else {
                w.transform_watchers.remove(&id);
            }
            Ok(None)
        });
    }
    api.bind(
        vm,
        e,
        "PhysicsGlobal_CheckTransformChanges",
        0,
        move |e, vm, _| Ok(Some(Value::I32(check(api, e, vm)?))),
    );
    api.bind(
        vm,
        e,
        "PhysicsGlobal_GetTransformChangeMode",
        0,
        |e, _, _| Ok(Some(Value::I32(e.world()?.transform_change_mode))),
    );
}

pub(crate) fn automatic(e: &Engine, vm: &mut Runtime, mode: i32) -> R<()> {
    if !e.since(6000, 5) {
        return Ok(());
    }
    {
        let w = e.world()?;
        if w.transform_change_mode != mode || w.transform_watchers.is_empty() {
            return Ok(());
        }
    }
    let api = store(e)?.dynamics.api;
    if let Some(api) = api {
        check(api, e, vm)?;
    }
    Ok(())
}

fn check(api: Api, e: &Engine, vm: &mut Runtime) -> R<i32> {
    // Snapshot before invoking managed code. A callback may dirty a different
    // watched transform that also appears later in this batch.
    let mut changes = Vec::new();
    for (&id, mask) in &mut e.world()?.transform_watchers {
        if *mask != 0 {
            changes.push((id, std::mem::take(mask)));
        }
    }
    send(api, e, vm, "TransformChangedCallback", &changes)?;
    Ok(changes.len() as i32)
}

pub(crate) fn reparented(e: &Engine, vm: &mut Runtime, tr: i32) -> R<()> {
    if !e.since(6000, 5) {
        return Ok(());
    }
    let mut changes = Vec::new();
    {
        let w = e.world()?;
        if w.transform_watchers.is_empty() {
            return Ok(());
        }
        let mut subtree = vec![tr];
        while let Some(id) = subtree.pop() {
            if w.transform_watchers.contains_key(&id) {
                changes.push((id, 128));
            }
            subtree.extend_from_slice(&w.tr(id)?.children);
        }
    }
    let api = store(e)?.dynamics.api;
    if let Some(api) = api {
        send(
            api,
            e,
            vm,
            "TransformParentHierarchyChangedCallback",
            &changes,
        )?;
    }
    Ok(())
}

fn send(api: Api, e: &Engine, vm: &mut Runtime, method: &str, changes: &[(i32, u8)]) -> R<()> {
    if changes.is_empty() {
        return Ok(());
    }
    let owner = api.name("PhysicsTransformWatcher");
    let module = e.managed_type(vm, &owner)?.assembly;
    let event = api.name("PhysicsEvents+TransformChangeEvent");
    let ty = e.managed_type(vm, &event)?;
    let entity = e.managed_type(vm, "UnityEngine.EntityId")?;
    let stride = vm
        .unmanaged_size(&ty)?
        .filter(|n| *n > 0)
        .ok_or_else(|| host("unknown PhysicsCore2D transform event layout"))?;
    let mut bytes = Vec::with_capacity(changes.len() * stride);
    for &(id, reason) in changes {
        let handle = entity_ids::encode(vm, &entity, id)?;
        let record = named(
            e,
            vm,
            &event,
            &[
                ("m_TransformId", handle),
                ("m_ChangeReason", Value::I32(reason.into())),
            ],
        )?;
        bytes.extend(vm.native_value_image(&ty, &record)?);
    }
    // Unity 6000.7 Linux 0x14a74c0 allocates Temp records. The original
    // callback converts the PhysicsBuffer into a NativeArray and disposes it.
    api.buffer_with(e, vm, &Value::I32(2), &bytes, stride, |vm, buffer| {
        vm.invoke_static(module, &owner, method, &[buffer])?;
        Ok(())
    })?;
    Ok(())
}
