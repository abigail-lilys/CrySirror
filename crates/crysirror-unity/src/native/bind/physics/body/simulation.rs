// SPDX-License-Identifier: MPL-2.0
use super::super::{COL, PHYS, member, on};
use super::*;
use crate::native::math::{bool_arg, boolean, f32_arg};

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for (name, scene) in [
        ("Simulate", false),
        ("Internal_Simulate", false),
        ("Simulate_Internal_Injected", true),
    ] {
        on(
            vm,
            e,
            PHYS,
            &[name],
            1 + usize::from(scene),
            true,
            move |e, vm, a| {
                if scene && crate::native::bind::physics::scene_index(vm, &a[0])? != 0 {
                    return Err(host("simulation requires the default physics scene"));
                }
                let dt = f32_arg(&a[usize::from(scene)])?;
                if dt > 0. && !auto::physics_flag(e, vm, "m_AutoSimulation", true)? {
                    simulate(e, vm, dt)?;
                }
                Ok(None)
            },
        );
    }
    // 2022.3 and later: (scene, step, stages, options). Only the run stage
    // (2) advances bodies; results are published with it.
    on(vm, e, PHYS, &["Simulate_Internal"], 4, true, |e, vm, a| {
        if crate::native::bind::physics::scene_index(vm, &a[0])? != 0 {
            return Err(host("simulation requires the default physics scene"));
        }
        let dt = f32_arg(&a[1])?;
        if dt > 0. && a[2].as_i32()? & 2 != 0 && !auto::physics_flag(e, vm, "m_AutoSimulation", true)? {
            simulate(e, vm, dt)?;
        }
        Ok(None)
    });
    on(vm, e, PHYS, &["SyncTransforms"], 0, true, |e, vm, _| {
        let mut slot = lock(e)?;
        if slot.is_some() || !e.world()?.rigidbodies.is_empty() {
            prepare(&mut slot, e, vm, e.clock()?.fixed_delta)?;
        }
        Ok(None)
    });
    for (name, articulation) in [("get_attachedRigidbody", false), ("get_attachedArticulationBody", true)] {
        on(vm, e, COL, &[name], 0, false, move |e, _, a| {
            let w = e.world()?;
            let id = w.id(&a[0])?;
            let go = w.owner(id)?;
            let owner = scene::owning_body(&w, w.transform_of(go)?)?
                .filter(|b| w.objects.get(b).is_some_and(|o| (o.class == crate::native::world::ARTICULATION) == articulation));
            Ok(Some(w.wrapper_opt(owner)))
        });
    }
    on(vm, e, PHYS, &["IgnoreCollision"], 3, true, |e, _, a| {
        let (c1, c2) = { let w = e.world()?; (w.id(&a[0])?, w.id(&a[1])?) };
        super::ignore_collision(e, c1, c2, bool_arg(&a[2])?)?;
        Ok(None)
    });
    on(vm, e, PHYS, &["GetIgnoreCollision"], 2, true, |e, _, a| {
        let (c1, c2) = { let w = e.world()?; (w.id(&a[0])?, w.id(&a[1])?) };
        Ok(boolean(super::ignored_pairs()?.contains(&(c1.min(c2), c1.max(c2)))))
    });
    for (name, write) in [
        ("IgnoreLayerCollision", true),
        ("GetIgnoreLayerCollision", false),
    ] {
        on(
            vm,
            e,
            PHYS,
            &[name],
            2 + usize::from(write),
            true,
            move |e, _, a| {
                let (i, j) = (a[0].as_i32()?, a[1].as_i32()?);
                if !(0..32).contains(&i) || !(0..32).contains(&j) {
                    return Ok(if write { None } else { boolean(false) });
                }
                let (f, _) = auto::static_fields(e, PHYS)?;
                if !write {
                    return Ok(boolean(scene::layer_filter(&f, i as u32) & (1 << j) == 0));
                }
                let ignore = bool_arg(&a[2])?;
                let mut rows: Vec<u32> = (0..32).map(|l| scene::layer_filter(&f, l)).collect();
                for (row, col) in [(i, j), (j, i)] {
                    if ignore {
                        rows[row as usize] &= !(1 << col);
                    } else {
                        rows[row as usize] |= 1 << col;
                    }
                }
                use crate::managed::Value as Field;
                auto::store(
                    e,
                    PHYS,
                    None,
                    "m_LayerCollisionMatrix",
                    Field::Array(rows.into_iter().map(|n| Field::Int(i64::from(n))).collect()),
                )?;
                Ok(None)
            },
        );
    }
}
