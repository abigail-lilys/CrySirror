// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Preserve original builtin serializers; only file capability/commit boundaries
//! are adapted. A successful native return follows the atomic commit.
use crate::natives::*;
use crysirror_tjs2::runtime::{Closure, Variant};
pub fn install(rt: &mut Rt) {
    for name in ["Dictionary", "Array"] {
        let Some(class) = rt.global_member(name).object_handle() else {
            continue;
        };
        let original = rt.object_member(class, "saveStruct");
        let Some(function) = original.object_handle() else {
            continue;
        };
        rt.set_object_member(class, "__crysirror_original_saveStruct", original);
        rt.register_object_native(
            class,
            "saveStruct",
            move |rt: &mut Rt, t, a: Vec<Variant>| {
                let target = this_of(rt, t, "saveStruct")?;
                let previous_barrier = std::mem::replace(&mut rt.host_mut().io_barrier, true);
                let result =
                    rt.call_function(Variant::Closure(Closure::new(function, Some(target))), a);
                rt.host_mut().io_barrier = previous_barrier;
                let value = result?;
                if !rt.host().writes.is_empty() {
                    rt.request_suspend();
                }
                Ok(value)
            },
        );
    }
}
pub fn poll(rt: &mut Rt) -> anyhow::Result<bool> {
    use crysirror_core::service::StorageWriteState;
    while let Some(write) = rt.host_mut().writes.front_mut() {
        match write.poll()? {
            StorageWriteState::Pending => return Ok(false),
            StorageWriteState::Ready => {
                rt.host_mut().writes.pop_front();
            }
            StorageWriteState::Failed(e) => anyhow::bail!("native atomic write failed: {e}"),
        }
    }
    Ok(true)
}
