// SPDX-License-Identifier: MPL-2.0
//! Exact Win64 Mono 5.5.6f1 3D mouse-event picking. The next release removed
//! the QueryTriggerInteraction parameter and uses a different binding.
use super::*;
use crate::native::{
    bind::{auto, physics},
    render::static_world::mask_value,
};
use crysirror_dotnet::clr::metadata::TypeSig;

const CALL: &str = "INTERNAL_CALL_RaycastTry";
const TOKEN: u32 = 0x0600_02ec;
const WIN64_MVID: [u8; 16] = [
    0xd2, 0xa1, 0x61, 0x50, 0xff, 0x0e, 0xa6, 0x40, 0xbe, 0x16, 0xa6, 0xc1, 0x75, 0x23, 0xd8, 0x09,
];

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.unity_version != "5.5.6f1" || e.build_target != Some(19) {
        return;
    }
    let Some((id, assembly)) = vm.assemblies().find(|(_, a)| a.name == "UnityEngine") else {
        return;
    };
    if assembly.module_version_id != WIN64_MVID {
        return;
    }
    let (Ok(owner), Ok(ray), Ok(query), Ok(go), Ok(method)) = (
        vm.find_type(id, C),
        vm.find_type(id, "UnityEngine.Ray"),
        vm.find_type(id, "UnityEngine.QueryTriggerInteraction"),
        vm.find_type(id, "UnityEngine.GameObject"),
        assembly.method(TOKEN),
    ) else {
        return;
    };
    let params = [
        TypeSig::Class(owner.token),
        TypeSig::ByRef(Box::new(TypeSig::ValueType(ray.token))),
        TypeSig::R4,
        TypeSig::I4,
        TypeSig::ValueType(query.token),
    ];
    if method.owner != owner.token
        || method.name != CALL
        || !props::mono6::matches_call(method, &params, &TypeSig::Class(go.token))
    {
        return;
    }
    on(vm, e, C, &[CALL], 5, true, pick);
}

pub(in crate::native::bind) fn pick(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let max_distance = f32_arg(&a[2])?;
    let (origin, direction) = physics::ray(e, vm, &a[1])?;
    let length = direction.length();
    // Stock Player normalizes only directions longer than this threshold.
    if max_distance < f32::EPSILON || !length.is_finite() || length <= 1e-5 {
        return Ok(Some(Value::Null));
    }
    let camera = e.world()?.id(&a[0])?;
    let (fields, _) = props::component_fields(e, camera)?;
    // This old internal call keeps the unused CLR layerMask argument, but the
    // Win64 Player replaces it with both Camera masks minus Ignore Raycast.
    let event_mask = fields
        .fields("crysirror")
        .map_or(u32::MAX, |camera| mask_value(camera, "eventMask"));
    let mask = mask_value(&fields, "m_CullingMask") & event_mask & !(1 << 2);
    let triggers = match a[4].as_i32()? {
        0 => auto::physics_flag(e, vm, "m_QueriesHitTriggers", true)?,
        1 => false,
        _ => true,
    };
    let hit = physics::first_hit_filtered(
        e,
        vm,
        origin,
        direction / length,
        max_distance,
        mask as i32,
        triggers,
    )?;
    let w = e.world()?;
    Ok(Some(w.wrapper_opt(hit.and_then(|c| w.owner(c).ok()))))
}

#[cfg(test)]
#[path = "legacy_pick_55_tests.rs"]
mod tests;
