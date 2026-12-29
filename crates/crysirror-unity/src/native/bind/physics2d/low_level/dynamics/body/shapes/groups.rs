// SPDX-License-Identifier: MPL-2.0
//! 6000.7 event groups are opaque session handles, independent of the
//! signed group index in the collision filter.
use super::*;

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    api.bind(
        vm,
        e,
        "PhysicsWorld_CreateGroup_Injected",
        1,
        move |e, vm, a| {
            // Linux 0x16b35a0 increments the global serial, not a world ID.
            let mut g = store(e)?;
            let s = &mut g.dynamics.shapes;
            s.group_serial = s
                .group_serial
                .checked_add(1)
                .ok_or_else(|| host("physics group IDs exhausted"))?;
            api.out(
                e,
                vm,
                "PhysicsWorld+PhysicsGroup",
                &s.group_serial.to_le_bytes(),
                &a[0],
            )
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsShape_GetPhysicsGroup_Injected",
        2,
        move |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            let group = store(e)?.dynamics.shapes.get(id)?.group;
            api.out(
                e,
                vm,
                "PhysicsWorld+PhysicsGroup",
                &group.to_le_bytes(),
                &a[1],
            )
        },
    );
    api.bind(
        vm,
        e,
        "PhysicsShape_SetPhysicsGroup_Injected",
        2,
        move |e, vm, a| {
            let id = body_id(vm, &a[0])?;
            let group = u64::from_le_bytes(handle(vm, &a[1])?);
            store(e)?.dynamics.shapes.get_mut(id)?.group = group;
            Ok(None)
        },
    );
    // Both material and filter spans validate lengths before modifying shapes.
    // Linux: 0x1668f86 and 0x1669976. The shared-value overload takes a
    // single struct by reference instead of a second ManagedSpanWrapper.
    for op in [
        "SetPhysicsGroupSpan",
        "SetContactFilterSpan",
        "SetContactFilterSpanAll",
        "SetSurfaceMaterialSpan",
        "SetSurfaceMaterialSpanAll",
        "WriteDefinitionSpan",
    ] {
        api.bind(
            vm,
            e,
            &format!("PhysicsShape_{op}_Injected"),
            2,
            move |e, vm, a| {
                let ids = batch::records(vm, &a[0], 8)?;
                if ids.is_empty() {
                    return Ok(Some(Value::I32(0)));
                }
                let mut g = store(e)?;
                let shapes = &mut g.dynamics.shapes;
                let mut invalid = 0;
                // Invalid entries still consume their input row. Return the number
                // of failures, not successes (0x1679d40, 0x150efa0, 0x150f450).
                let ids = ids
                    .chunks_exact(8)
                    .enumerate()
                    .map(|(i, row)| (i, u64::from_le_bytes(row.try_into().unwrap())));
                match op {
                    "SetPhysicsGroupSpan" => {
                        let group = u64::from_le_bytes(handle(vm, &a[1])?);
                        for (_, id) in ids {
                            if let Some(item) = shapes.objects.get_mut(&id) {
                                item.group = group;
                            } else {
                                invalid += 1;
                            }
                        }
                    }
                    "WriteDefinitionSpan" => {
                        // 0x165f61f compares old density, 0x165fa19 applies the
                        // definition and 0x165fd1f updates affected bodies.
                        let def = Definition::read(vm, &a[1])?;
                        let mut dirty = std::collections::BTreeSet::new();
                        for (_, id) in ids {
                            if !shapes.objects.contains_key(&id) {
                                invalid += 1;
                                continue;
                            }
                            if let Some(body) = shapes.write_definition(id, def.clone())? {
                                dirty.insert(body);
                            }
                        }
                        for body in dirty {
                            g.dynamics.refresh_mass(body)?;
                        }
                    }
                    _ => {
                        let (field, name) = if op.starts_with("SetSurfaceMaterial") {
                            ("surfaceMaterial", "PhysicsShape+SurfaceMaterial")
                        } else {
                            ("contactFilter", "PhysicsShape+ContactFilter")
                        };
                        let ty = e.managed_type(vm, &api.name(name))?;
                        let stride = vm
                            .unmanaged_size(&ty)?
                            .filter(|s| (1..=1024).contains(s))
                            .ok_or_else(|| host("invalid shape property stride"))?;
                        let all = op.ends_with("All");
                        let images = if all {
                            image(vm, &a[1])?
                        } else {
                            batch::records(vm, &a[1], stride)?
                        };
                        if images.len() != stride * if all { 1 } else { ids.len() } {
                            return Err(host("shape and property counts differ"));
                        }
                        for (i, id) in ids {
                            if !shapes.objects.contains_key(&id) {
                                invalid += 1;
                                continue;
                            }
                            let start = if all { 0 } else { i * stride };
                            let value =
                                vm.native_value_from_image(&ty, &images[start..start + stride])?;
                            shapes.update_property(id, api, e, vm, field, false, value)?;
                        }
                    }
                }
                Ok(Some(Value::I32(invalid)))
            },
        );
    }
}
