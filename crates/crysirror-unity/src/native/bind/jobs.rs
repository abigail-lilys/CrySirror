// SPDX-License-Identifier: MPL-2.0
//! User-order transform references stored by UnityEngine.Jobs.TransformAccessArray.
//! The 2019.4 player (0x7faee0) grows the capacity to twice the new length.
pub(super) mod schedule;
mod transform;

use super::on;
use crate::native::{Engine, R, Shared, host, world::World};
use crysirror_dotnet::clr::{Error, Runtime, Value};
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct Arrays {
    scheduler: schedule::Scheduler,
    next: isize,
    live: HashMap<isize, Array>,
}

struct Array {
    ids: Vec<Option<i32>>,
    capacity: usize,
    // Kept with the allocation, as Unity does, for eventual scheduled traversal.
    _desired_job_count: i32,
}

fn bad_index() -> Error {
    Error::Managed {
        type_name: "System.IndexOutOfRangeException".into(),
        message: "TransformAccessArray index out of bounds".into(),
        stack_trace: Vec::new(),
    }
}

impl Array {
    fn ensure_capacity(&mut self, required: usize) -> R<()> {
        if required > self.capacity {
            self.capacity = required
                .checked_mul(2)
                .filter(|&n| n <= i32::MAX as usize)
                .ok_or_else(|| host("TransformAccessArray capacity overflow"))?;
        }
        Ok(())
    }

    fn index(&self, value: &Value) -> R<usize> {
        usize::try_from(value.as_i32()?)
            .ok()
            .filter(|&i| i < self.ids.len())
            .ok_or_else(bad_index)
    }
}

fn access<T>(e: &Engine, value: &Value, f: impl FnOnce(&mut Array) -> R<T>) -> R<T> {
    let mut arrays = crate::native::lock(&e.transform_arrays, "transform arrays")?;
    let array = arrays
        .live
        .get_mut(&value.as_native_int()?)
        .ok_or_else(|| host("released TransformAccessArray"))?;
    f(array)
}

fn transform(w: &World, value: &Value) -> R<Option<i32>> {
    if value.is_null() {
        return Ok(None);
    }
    let id = w.try_id(value);
    if let Some(id) = id {
        w.tr(id)?;
    }
    Ok(id)
}

/// Populate an existing TransformAccessArray passed by address from a native call.
/// Only the array handle crosses this boundary, never a host pointer.
pub(crate) fn populate_transforms(e: &Engine, vm: &mut Runtime, ptr: usize, ids: Vec<Option<i32>>) -> R<()> {
    vm.check_guest_range(ptr, std::mem::size_of::<isize>())?;
    let raw = vm.read_native(ptr, std::mem::size_of::<isize>())?;
    let handle = isize::from_le_bytes(raw.try_into().map_err(|_| host("invalid TransformAccessArray"))?);
    access(e, &Value::NativeInt(handle), |array| {
        array.ensure_capacity(ids.len())?;
        array.ids = ids;
        Ok(())
    })
}
pub(crate) fn executing_transform(e: &Engine, vm: &mut Runtime, value: &Value) -> R<i32> {
    schedule::transform_id(e, vm, value)
}

/// The job struct type of a job reflection-data handle.
pub(crate) fn reflection_type(e: &Engine, handle: isize) -> R<crysirror_dotnet::clr::TypeHandle> {
    schedule::reflection_type(e, handle)
}

/// Run a job reflection's producer on job data at `address`.
pub(crate) fn run_producer(e: &Engine, vm: &mut Runtime, handle: isize, address: usize, arg0: isize, arg1: isize) -> R<()> {
    schedule::run_producer(e, vm, handle, address, arg0, arg1)
}

/// Run a two-struct (update, kernel) producer.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_producer2(e: &Engine, vm: &mut Runtime, handle: isize, first: usize, second: isize, second_address: usize, arg0: isize, arg1: isize) -> R<()> {
    schedule::run_producer2(e, vm, handle, first, second, second_address, arg0, arg1)
}

/// Complete every scheduled job.
pub(crate) fn complete_all(e: &Engine, vm: &mut Runtime) -> R<()> {
    schedule::flush(e, vm)
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    schedule::install(vm, e);
    transform::install(vm, e);
    const TY: &str = "UnityEngine.Jobs.TransformAccessArray";
    on(vm, e, TY, &["Create"], 2, true, |e, _, a| {
        let capacity = usize::try_from(a[0].as_i32()?)
            .map_err(|_| host("negative TransformAccessArray capacity"))?;
        let mut arrays = crate::native::lock(&e.transform_arrays, "transform arrays")?;
        let id = arrays
            .next
            .checked_add(1)
            .ok_or_else(|| host("TransformAccessArray handle limit"))?;
        arrays.next = id;
        arrays.live.insert(
            id,
            Array {
                ids: Vec::new(),
                capacity,
                _desired_job_count: a[1].as_i32()?,
            },
        );
        Ok(Some(Value::NativeInt(id)))
    });
    on(
        vm,
        e,
        TY,
        &["DestroyTransformAccessArray"],
        1,
        true,
        |e, _, a| {
            crate::native::lock(&e.transform_arrays, "transform arrays")?
                .live
                .remove(&a[0].as_native_int()?);
            Ok(None)
        },
    );
    on(vm, e, TY, &["GetLength"], 1, true, |e, _, a| {
        Ok(Some(Value::I32(access(e, &a[0], |array| {
            Ok(array.ids.len() as i32)
        })?)))
    });
    on(vm, e, TY, &["GetCapacity"], 1, true, |e, _, a| {
        Ok(Some(Value::I32(access(e, &a[0], |array| {
            Ok(array.capacity as i32)
        })?)))
    });
    on(vm, e, TY, &["SetCapacity"], 2, true, |e, _, a| {
        let n = a[1].as_i32()?;
        access(e, &a[0], |array| {
            if n >= array.ids.len() as i32 {
                array.capacity = n as usize;
            }
            Ok(())
        })?;
        Ok(None)
    });
    on(vm, e, TY, &["SetTransforms"], 2, true, |e, vm, a| {
        let values = if a[1].is_null() {
            Vec::new()
        } else {
            vm.array_values(&a[1])?
        };
        let w = e.world()?;
        let ids = values
            .iter()
            .map(|v| transform(&w, v))
            .collect::<R<Vec<_>>>()?;
        access(e, &a[0], |array| {
            array.ensure_capacity(ids.len())?;
            array.ids = ids;
            Ok(())
        })?;
        Ok(None)
    });
    on(vm, e, TY, &["Add"], 2, true, |e, _, a| {
        let w = e.world()?;
        let id = transform(&w, &a[1])?;
        access(e, &a[0], |array| {
            array
                .ids
                .try_reserve(1)
                .map_err(|_| host("TransformAccessArray allocation failed"))?;
            array.ensure_capacity(array.ids.len() + 1)?;
            array.ids.push(id);
            Ok(())
        })?;
        Ok(None)
    });
    on(vm, e, TY, &["AddTransformHandle"], 2, true, |e, vm, a| {
        let id = super::transform_handle::target(e, vm, &a[1])?;
        access(e, &a[0], |array| {
            array.ensure_capacity(array.ids.len() + 1)?;
            array.ids.push(id);
            Ok(())
        })?;
        Ok(None)
    });
    on(vm, e, TY, &["AddInstanceId"], 2, true, |e, _, a| {
        let id = {
            let w = e.world()?;
            let id = w.generation_from_instance_id(a[1].as_i32()?);
            if let Some(id) = id {
                w.tr(id)?;
            }
            id
        };
        access(e, &a[0], |array| {
            array.ensure_capacity(array.ids.len() + 1)?;
            array.ids.push(id);
            Ok(())
        })?;
        Ok(None)
    });
    on(vm, e, TY, &["GetTransform"], 2, true, |e, _, a| {
        let id = access(e, &a[0], |array| Ok(array.ids[array.index(&a[1])?]))?;
        Ok(Some(e.world()?.wrapper_opt(id)))
    });
    on(vm, e, TY, &["SetTransform"], 3, true, |e, _, a| {
        let w = e.world()?;
        let id = transform(&w, &a[2])?;
        access(e, &a[0], |array| {
            let i = array.index(&a[1])?;
            array.ids[i] = id;
            Ok(())
        })?;
        Ok(None)
    });
    on(vm, e, TY, &["RemoveAtSwapBack"], 2, true, |e, _, a| {
        access(e, &a[0], |array| {
            let i = array.index(&a[1])?;
            array.ids.swap_remove(i);
            Ok(())
        })?;
        Ok(None)
    });
}

pub(crate) use schedule::flush;
pub(super) use schedule::{handle, wait};
