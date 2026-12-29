// SPDX-License-Identifier: MPL-2.0
//! Unity native allocator labels over CLR domain-owned memory. Pointers may
//! enter CIL pointer arithmetic, which validates access in that same domain.
use super::on;
use crate::native::{Engine, R, Shared, host, lock};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value};
use std::collections::{HashMap, HashSet};

mod tracked;
mod safety56;
pub(super) use tracked::{read_mesh_slice, read_mesh_source};

const TEMP: i32 = 2;
const TEMP_JOB: i32 = 3;
const PERSISTENT: i32 = 4;
/// Unity 6: memory which lives as long as the scripting domain.
const DOMAIN: i32 = 6;

#[derive(Default)]
pub(crate) struct Allocations {
    labels: HashMap<usize, i32>,
    temporary: HashSet<usize>,
    safety56: safety56::Pool,
    tracked: HashSet<usize>,
}

impl Allocations {
    #[cfg(test)]
    pub(super) fn temp_jobs(&self) -> usize {
        self.labels.values().filter(|&&label| label == TEMP_JOB).count()
    }

    /// Forget a block freed by a native owner (DSPGraph job memory).
    pub(crate) fn forget(&mut self, address: usize) {
        self.labels.remove(&address);
        self.temporary.remove(&address);
        self.tracked.remove(&address);
    }
}

/// BRG transfers ownership of TempJob draw-command arrays to the renderer.
/// Never release arbitrary managed, GPU or persistent memory through those pointers.
pub(super) fn release_temp_job(e: &Engine, vm: &mut Runtime, address: usize) -> R<()> {
    let mut allocations = lock(&e.collection_memory, "Unity allocations")?;
    if allocations.labels.get(&address) != Some(&TEMP_JOB) {
        return Err(host("expected a TempJob draw command allocation"));
    }
    vm.release_domain_storage(address)?;
    allocations.forget(address);
    Ok(())
}

pub(crate) fn expire_temp(e: &Engine, vm: &mut Runtime) -> R<()> {
    #[cfg(feature = "il2cpp-guest")]
    crate::player_il2cpp::expire_guest_temp(e);
    let mut allocations = lock(&e.collection_memory, "Unity allocations")?;
    let Allocations { labels, temporary, tracked, .. } = &mut *allocations;
    for address in temporary.drain() {
        vm.release_domain_storage(address)?;
        labels.remove(&address);
        tracked.remove(&address);
    }
    Ok(())
}

fn count(v: &Value) -> R<usize> {
    let n = match v {
        Value::I32(n) => i64::from(*n),
        _ => v.as_i64()?,
    };
    usize::try_from(n).map_err(|_| host("invalid Unity native byte count"))
}

/// Copies `bytes` into a new Persistent native allocation (released by the
/// game through `UnsafeUtility.Free`, as player-allocated NativeArray
/// results are).
pub(crate) fn persistent_bytes(e: &crate::native::Engine, vm: &mut Runtime, bytes: &[u8]) -> crate::native::R<usize> {
    let address = vm.allocate_domain_storage(bytes.len().max(1), 16)?;
    vm.write_native(address, bytes)?;
    let mut allocations = lock(&e.collection_memory, "Unity allocations")?;
    allocations.labels.try_reserve(1).map_err(|_| host("Unity allocation table exhausted"))?;
    allocations.labels.insert(address, PERSISTENT);
    Ok(address)
}

/// Transfer a complete persistent allocation to a native consumer. Reject
/// slices, temporary memory and addresses owned by other CLR services.
pub(super) fn take_persistent(e:&Engine, vm:&Runtime, address:usize, len:usize) -> R<()> {
    let mut allocations=lock(&e.collection_memory, "Unity allocations")?;
    if allocations.labels.get(&address)!=Some(&PERSISTENT) || vm.domain_storage_length(address).is_none_or(|n|n<len) {
        return Err(host("expected a live persistent Unity allocation"));
    }
    allocations.forget(address);
    Ok(())
}

/// Releases a block from `persistent_bytes`; null is allowed.
pub(crate) fn release_bytes(e: &crate::native::Engine, vm: &mut Runtime, address: usize) -> crate::native::R<()> {
    if address != 0 && lock(&e.collection_memory, "Unity allocations")?.labels.remove(&address).is_some() {
        vm.release_domain_storage(address)?;
    }
    Ok(())
}

/// `UnsafeUtility.Malloc(size, alignment, allocator)`.
/// Let a persistent block also be released by the tracked allocator.
pub(super) fn track(e: &Engine, address: usize) -> R<()> {
    lock(&e.collection_memory, "Unity allocations")?.tracked.insert(address);
    Ok(())
}

pub(super) fn malloc(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let allocator = a[2].as_i32()?;
    // The player returns null for invalid/inactive allocator labels.
    if !matches!(allocator, TEMP | TEMP_JOB | PERSISTENT) && !(allocator == DOMAIN && e.since(6000, 0)) {
        return Ok(Some(Value::NativeInt(0)));
    }
    let size = count(&a[0])?.max(1);
    let alignment = usize::try_from(a[1].as_i32()?)
        .map_err(|_| host("negative allocation alignment"))?
        .max(16);
    let mut allocations = lock(&e.collection_memory, "Unity allocations")?;
    allocations
        .labels
        .try_reserve(1)
        .map_err(|_| host("Unity allocation table exhausted"))?;
    if allocator == TEMP {
        allocations
            .temporary
            .try_reserve(1)
            .map_err(|_| host("Unity frame allocator exhausted"))?;
    }
    let address = vm.allocate_domain_storage(size, alignment)?;
    allocations.labels.insert(address, allocator);
    if allocator == TEMP {
        allocations.temporary.insert(address);
    }
    Ok(Some(Value::NativeInt(address as isize)))
}

/// `UnsafeUtility.Realloc(memory, size, alignment, allocator)`: a larger or
/// smaller block with the common part copied.
fn realloc(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let old = a[0].as_native_int()? as usize;
    let moved = malloc(e, vm, &a[1..4])?;
    let Some(Value::NativeInt(new)) = moved else { return Ok(moved) };
    if old != 0 && new != 0 {
        if lock(&e.collection_memory, "Unity allocations")?.labels.get(&old) != Some(&a[3].as_i32()?) {
            return Err(host("Unity native pointer does not belong to this allocator"));
        }
        let length = vm.domain_storage_length(old).ok_or_else(|| host("reallocated block is not live"))?;
        vm.move_guest_memory(new as usize, old, length.min(count(&a[1])?))?;
        vm.release_domain_storage(old)?;
        lock(&e.collection_memory, "Unity allocations")?.forget(old);
    }
    Ok(moved)
}

fn holds_container(vm: &mut Runtime, ty: &TypeHandle) -> R<bool> {
    if ty.is_builtin() || !vm.value_type_handle(ty)? {
        return Ok(false);
    }
    const ATTRIBUTE: &str = "Unity.Collections.LowLevel.Unsafe.NativeContainerAttribute";
    if vm.assembly(ty.assembly)?.has_custom_attribute(ty.token, ATTRIBUTE)? {
        return Ok(true);
    }
    for field in vm.instance_fields(ty)? {
        let field = vm.field_type(&field)?;
        // An enum's value field has a primitive type.
        if field != *ty && holds_container(vm, &field)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn install(vm: &mut Runtime, engine: &Shared) {
    if tracked::install(vm, engine) {
        super::mesh::install_tracked_uploads(vm, engine);
    }
    const TY: &str = "Unity.Collections.LowLevel.Unsafe.UnsafeUtility";
    // Unity 6000.5+ uses Unsafe.As<Array, byte[]> followed by ldelema.
    // Alias only the requested blittable storage, without changing CLR
    // array type checks or handing CIL an unbounded native address.
    if vm.assemblies().any(|(asm, a)| {
        matches!(a.name.as_str(), "UnityEngine.CoreModule" | "UnityEngine.ManagedKernelModule")
            && vm.find_method(asm, TY, "GetByteSpanFromArray", 3).is_ok()
    }) {
        vm.bind(
            crysirror_dotnet::clr::runtime::MethodKey::new(
                TY, "GetByteSpanFromArray", &["System.Array", "System.Int32", "System.Int32"], true,
            ),
            |vm, a| Ok(Some(vm.array_byte_span(&a[0], a[1].as_i32()?, a[2].as_i32()?)?)),
        );
    }
    for owner in [TY, "UnityEngine.UnsafeUtility"] {
        on(vm, engine, owner, &["Malloc"], 3, true, malloc);
        on(vm, engine, owner, &["Free"], 2, true, |e, vm, a| {
            let address = a[0].as_native_int()? as usize;
            if address == 0 {
                return Ok(None);
            }
            let allocator = a[1].as_i32()?;
            let mut allocations = lock(&e.collection_memory, "Unity allocations")?;
            if allocations.labels.get(&address) != Some(&allocator) {
                return Err(host(
                    "Unity native pointer does not belong to this allocator",
                ));
            }
            vm.release_domain_storage(address)?;
            allocations.forget(address);
            Ok(None)
        });
        on(
            vm,
            engine,
            owner,
            &["MemCpy", "MemMove"],
            3,
            true,
            |_, vm, a| {
                vm.move_guest_memory(
                    a[0].as_native_int()? as usize,
                    a[1].as_native_int()? as usize,
                    count(&a[2])?,
                )?;
                Ok(None)
            },
        );
    }
    on(
        vm,
        engine,
        "UnityEngine.UnsafeUtility",
        &["MemClear"],
        2,
        true,
        |_, vm, a| {
            vm.fill_guest_memory(a[0].as_native_int()? as usize, 0, count(&a[1])?)?;
            Ok(None)
        },
    );
    on(vm, engine, TY, &["Realloc"], 4, true, realloc);
    on(vm, engine, TY, &["MemSwap"], 3, true, |_, vm, a| {
        let (left, right, length) = (a[0].as_native_int()? as usize, a[1].as_native_int()? as usize, count(&a[2])?);
        vm.check_guest_range(left, length)?;
        vm.check_guest_range(right, length)?;
        let (l, r) = (vm.read_native(left, length)?, vm.read_native(right, length)?);
        vm.write_native(left, &r)?;
        vm.write_native(right, &l)?;
        Ok(None)
    });
    // Pinning hands out the object's data address under a pinned GC handle.
    for (name, owner) in [("PinGCObjectAndGetAddress", TY), ("PinSystemArrayAndGetAddress", TY), ("PinSystemObjectAndGetAddress", TY)] {
        on(vm, engine, owner, &[name], 2, true, |_, vm, a| {
            let (handle, address) = vm.pin_gc_object(a[0].as_object()?)?;
            crate::native::math::put(vm, &a[1], Value::I64(handle as i64))?;
            Ok(Some(Value::NativeInt(address)))
        });
    }
    on(vm, engine, TY, &["ReleaseGCObject"], 1, true, |_, vm, a| {
        vm.free_gc_handle(a[0].as_i64()? as isize)?;
        Ok(None)
    });
    // The pointer stored is the pinned object's address; the pin is kept.
    on(vm, engine, TY, &["CopyObjectAddressToPtr"], 2, true, |_, vm, a| {
        let (_, address) = vm.pin_gc_object(a[0].as_object()?)?;
        vm.write_native(a[1].as_native_int()? as usize, &(address as usize).to_le_bytes())?;
        Ok(None)
    });
    for (name, header) in [("GetFieldOffsetInStruct", 0usize), ("GetFieldOffsetInClass", 2 * std::mem::size_of::<usize>())] {
        on(vm, engine, TY, &[name], 1, true, move |_, vm, a| {
            let f = vm.field_of_object(&a[0])?.ok_or_else(|| host("GetFieldOffset requires a FieldInfo"))?;
            let offset = vm.field_native_offset(&f)?.ok_or_else(|| host("field offset of a type with managed references"))?;
            Ok(Some(Value::I32((offset + header) as i32)))
        });
    }
    on(vm, engine, TY, &["IsUnmanaged", "IsValidNativeContainerElementType"], 1, true, |_, vm, a| {
        let ty = vm.type_of_object(&a[0])?.ok_or_else(|| host("IsUnmanaged requires a type"))?;
        Ok(Some(Value::I32(i32::from(vm.value_type_handle(&ty)? && vm.is_reference_free(&ty)?))))
    });
    // 1: managed references inside, 2: a native container inside.
    on(vm, engine, TY, &["GetScriptingTypeFlags"], 1, true, |_, vm, a| {
        let ty = vm.type_of_object(&a[0])?.ok_or_else(|| host("GetScriptingTypeFlags requires a type"))?;
        let references = !(vm.value_type_handle(&ty)? && vm.is_reference_free(&ty)?);
        Ok(Some(Value::I32(i32::from(references) | i32::from(holds_container(vm, &ty)?) << 1)))
    });
    for owner in [TY, "UnityEngine.UnsafeUtility"] {
        on(vm, engine, owner, &["LogError"], 3, true, |e, vm, a| {
            let msg = if a[0].is_null() { String::new() } else { crate::native::text(vm, &a[0])? };
            let file = if a[1].is_null() { String::new() } else { crate::native::text(vm, &a[1])? };
            e.warn(format!("{msg} ({file}:{})", a[2].as_i32()?));
            Ok(None)
        });
    }
    on(vm, engine, "UnityEngine.UnsafeUtility", &["SizeOfStruct"], 1, true, |_, vm, a| {
        let ty = vm.type_of_object(&a[0])?.ok_or_else(|| host("SizeOfStruct requires a type"))?;
        Ok(Some(Value::I32(vm.unmanaged_size(&ty)?.unwrap_or(0) as i32)))
    });
    // A player starts with leak detection disabled and records nothing.
    on(vm, engine, TY, &["GetLeakDetectionMode"], 0, true, |e, _, _| Ok(Some(Value::I32(e.gfx()?.leak_detection.unwrap_or(1)))));
    on(vm, engine, TY, &["SetLeakDetectionMode"], 1, true, |e, _, a| {
        e.gfx()?.leak_detection = Some(a[0].as_i32()?);
        Ok(None)
    });
    for (name, arity) in [("CheckForLeaks", 0), ("ForgiveLeaks", 0), ("LeakErase", 2), ("LeakRecord", 3)] {
        on(vm, engine, TY, &[name], arity, true, |_, _, _| Ok(Some(Value::I32(0))));
    }
    if engine.unity_version.starts_with("5.6.") {
        safety56::install(vm, engine);
    } else {
        // AtomicSafetyHandle is the editor's container safety system; the
        // player has no checks: handles are created valid and checks pass.
        const ASH: &str = "UnityEngine.AtomicSafetyHandle";
        on(vm, engine, ASH, &["Create_Injected"], 1, true, |e, vm, a| {
            static NEXT: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0x4153_0000);
            let node = NEXT.fetch_add(16, std::sync::atomic::Ordering::Relaxed);
            let v = super::text::make_struct(e, vm, ASH, &[("versionNode", Value::NativeInt(node)), ("version", Value::I32(1))])?;
            crate::native::math::put(vm, &a[0], v)?;
            Ok(None)
        });
        on(vm, engine, ASH, &[
            "Release_Injected", "CheckDeallocateAndThrow_Injected", "CheckGetSecondaryDataPointerAndThrow_Injected",
            "CheckReadAndThrowNoEarlyOut_Injected", "CheckWriteAndBumpSecondaryVersion_Injected", "CheckWriteAndThrowNoEarlyOut_Injected",
            "EnforceAllBufferJobsHaveCompletedAndRelease_Injected", "PrepareUndisposable", "UseSecondaryVersion",
        ], 1, true, |_, _, _| Ok(None));
    }
    on(vm, engine, TY, &["MemCmp"], 3, true, |_, vm, a| {
        let (left, right, length) = (
            a[0].as_native_int()? as usize,
            a[1].as_native_int()? as usize,
            count(&a[2])?,
        );
        vm.check_guest_range(left, length)?;
        vm.check_guest_range(right, length)?;
        for i in (0..length).step_by(16 * 1024) {
            let n = (length - i).min(16 * 1024);
            let a = vm.read_native(left + i, n)?;
            let b = vm.read_native(right + i, n)?;
            if let Some((a, b)) = a.iter().zip(&b).find(|(a, b)| a != b) {
                return Ok(Some(Value::I32(i32::from(*a) - i32::from(*b))));
            }
        }
        Ok(Some(Value::I32(0)))
    });
    on(vm, engine, TY, &["MemCpyReplicate"], 4, true, |_, vm, a| {
        let dest = a[0].as_native_int()? as usize;
        let src = a[1].as_native_int()? as usize;
        let (width, n) = (count(&a[2])?, count(&a[3])?);
        let len = width
            .checked_mul(n)
            .ok_or_else(|| host("replicated byte count overflow"))?;
        if len == 0 {
            return Ok(None);
        }
        vm.check_guest_range(dest, len)?;
        vm.move_guest_memory(dest, src, width)?;
        let mut initialized = width;
        while initialized < len {
            let span = initialized.min(len - initialized);
            vm.move_guest_memory(dest + initialized, dest, span)?;
            initialized += span;
        }
        Ok(None)
    });
    on(vm, engine, TY, &["MemCpyStride"], 6, true, |_, vm, a| {
        let dest = a[0].as_native_int()? as usize;
        let src = a[2].as_native_int()? as usize;
        let (ds, ss) = (a[1].as_i32()?, a[3].as_i32()?);
        let (width, n) = (count(&a[4])?, count(&a[5])?);
        if n == 0 || width == 0 {
            return Ok(None);
        }
        let address = |base: usize, stride: i32, i: usize| -> R<usize> {
            let delta = i64::from(stride) * i as i64;
            usize::try_from(base as i128 + i128::from(delta))
                .map_err(|_| host("strided address overflow"))
        };
        for (base, stride) in [(src, ss), (dest, ds)] {
            let end = address(base, stride, n - 1)?;
            let extent = base
                .abs_diff(end)
                .checked_add(width)
                .ok_or_else(|| host("strided extent overflow"))?;
            vm.check_guest_range(base.min(end), extent)?;
        }
        if ds == 0 {
            vm.move_guest_memory(dest, address(src, ss, n - 1)?, width)?;
        } else if ds as usize == width && ss == ds {
            vm.move_guest_memory(
                dest,
                src,
                width
                    .checked_mul(n)
                    .ok_or_else(|| host("strided copy overflow"))?,
            )?;
        } else {
            for i in 0..n {
                vm.move_guest_memory(address(dest, ds, i)?, address(src, ss, i)?, width)?;
            }
        }
        Ok(None)
    });
    on(vm, engine, TY, &["MemSet"], 3, true, |_, vm, a| {
        vm.fill_guest_memory(
            a[0].as_native_int()? as usize,
            a[1].as_i32()? as u8,
            count(&a[2])?,
        )?;
        Ok(None)
    });
}
