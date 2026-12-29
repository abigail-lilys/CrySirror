// SPDX-License-Identifier: MPL-2.0
//! Unity 6000.7 draw selections. Linux 0x16013d0 counts rejected handles,
//! not successful writes. Repeated handles are valid and batches can span
//! worlds. Clearing selection leaves each independent worldDrawing intact.
use super::*;

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    for kind in ["Body", "Shape", "Joint"] {
        api.bind(
            vm,
            e,
            &format!("Physics{kind}_GetSelectedDrawing_Injected"),
            1,
            move |e, vm, a| {
                let id = body_id(vm, &a[0])?;
                let mut g = store(e)?;
                let Some(slot) = user_data::slots(&mut g.dynamics, kind, id) else {
                    e.warn("Drawing selection on invalid physics handle");
                    return Ok(boolean(false));
                };
                Ok(boolean(slot.draw_selected))
            },
        );
        api.bind(
            vm,
            e,
            &format!("Physics{kind}_SetSelectedDrawing_Injected"),
            2,
            move |e, vm, a| {
                let selected = bool_arg(&a[1])?;
                if member(vm, &a[0], "begin")?.as_native_int()? == 0
                    || member(vm, &a[0], "length")?.as_i32()? <= 0
                {
                    e.warn("Empty physics draw selection");
                    return Ok(Some(Value::I32(0)));
                }
                let rows = batch::records(vm, &a[0], 8)?;
                let mut g = store(e)?;
                let mut invalid = 0;
                for item in rows.chunks_exact(8) {
                    let id = u64::from_le_bytes(item.try_into().unwrap());
                    match user_data::slots(&mut g.dynamics, kind, id) {
                        Some(slot) => slot.draw_selected = selected,
                        None => invalid += 1,
                    }
                }
                if invalid > 0 {
                    e.warn("Invalid handles in physics draw selection");
                }
                Ok(Some(Value::I32(invalid)))
            },
        );
    }
    // 16b62e4–16b6397 skips a locked world and clears only the three
    // member selection flags at offsets 0x6f, 0x12a and 0x43.
    api.bind(
        vm,
        e,
        "PhysicsWorld_ClearDrawSelected_Injected",
        1,
        |e, vm, a| {
            let world = world_id(vm, &a[0])?;
            let mut g = store(e)?;
            let s = &mut g.dynamics;
            let Some(w) = s.worlds.get(&world) else {
                e.warn("ClearDrawSelected on invalid PhysicsWorld");
                return Ok(None);
            };
            if w.simulating {
                return Ok(None);
            }
            for b in s.bodies.values_mut().filter(|b| b.world == world) {
                b.slots.draw_selected = false;
                for key in &b.shapes {
                    if let Some(shape) = s.shapes.objects.get_mut(key) {
                        shape.slots.draw_selected = false;
                    }
                }
            }
            for j in s.joints.objects.values_mut().filter(|j| j.world == world) {
                j.slots.draw_selected = false;
            }
            Ok(None)
        },
    );
}
