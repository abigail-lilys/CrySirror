// SPDX-License-Identifier: MPL-2.0
//! Exact recent Unity Mono NativeArray allocation and ownership.
use super::*;
use crate::native::bind::props::mono6;
use crysirror_dotnet::clr::{metadata::TypeSig, runtime::MethodKey};

const OWNER: &str = "Unity.Collections.LowLevel.Unsafe.UnsafeUtility";
const LABEL: &str = "Unity.Collections.Allocator";
// Model frame, job and persistent storage, not profiler stack capture,
// custom labels or background worker allocation domains.
const TRACKED_ALLOCATION: &str = "MallocTracked";
const TRACKED_RELEASE: &str = "FreeTracked";

pub(super) fn install(vm: &mut Runtime, e: &Shared) -> bool {
    let Some((core, _)) = vm.assemblies().find(|(_, a)| {
        a.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, a.module_version_id)
    }) else {
        return false;
    };
    let asm = if e.unity_version == "6000.7.0f1" {
        let Some((kernel, _)) = vm.assemblies().find(|(_, a)| {
            a.name == "UnityEngine.ManagedKernelModule"
                && a.module_version_id
                    == [
                        0x49, 0xe1, 0xa5, 0x6c, 0xc4, 0xb4, 0xff, 0x4c, 0x88, 0xf2, 0xda, 0xbd,
                        0x95, 0x33, 0xf4, 0x9e,
                    ]
        }) else {
            return false;
        };
        kernel
    } else {
        core
    };
    let Ok(allocator) = vm.find_type(asm, LABEL) else {
        return false;
    };
    let pointer = TypeSig::Ptr(Box::new(TypeSig::Void));
    let enum_sig = TypeSig::ValueType(allocator.token);
    let mut alloc_args = vec![TypeSig::I8, TypeSig::I4, enum_sig.clone(), TypeSig::I4];
    let mut alloc_key = vec!["System.Int64", "System.Int32", LABEL, "System.Int32"];
    let has_memory_label = matches!(
        e.unity_version.as_str(),
        "6000.3.30f1" | "6000.4.12f1" | "6000.5.11f1" | "6000.6.12f1" | "6000.7.0f1"
    );
    if has_memory_label {
        alloc_args.push(TypeSig::I);
        alloc_key.push("System.IntPtr");
    }
    let Ok(owner) = vm.find_type(asm, OWNER) else {
        return false;
    };
    let Ok(module) = vm.assembly(asm) else {
        return false;
    };
    let Ok(ty) = module.type_def(owner.token) else {
        return false;
    };
    // The original 6000.3+ module also has a managed FreeTracked(void*,
    // MemoryLabel) overload. Arity is not enough to identify the icall.
    let unique_slot = |name: &str, parameters: &[TypeSig], return_type: &TypeSig| {
        ty.methods
            .iter()
            .filter_map(|token| module.method(*token).ok())
            .filter(|m| m.name == name && mono6::matches_call(m, parameters, return_type))
            .count()
            == 1
    };
    if !unique_slot(TRACKED_ALLOCATION, &alloc_args, &pointer)
        || !unique_slot(TRACKED_RELEASE, &[pointer, enum_sig], &TypeSig::Void)
        || vm.has_any_binding(OWNER, TRACKED_ALLOCATION, alloc_key.len(), true)
        || vm.has_any_binding(OWNER, TRACKED_RELEASE, 2, true)
    {
        return false;
    }
    let e1 = e.clone();
    vm.bind(
        MethodKey::new(OWNER, TRACKED_ALLOCATION, &alloc_key, true),
        move |vm, a| {
            let [
                _,
                _,
                Value::I32(TEMP | TEMP_JOB | PERSISTENT),
                Value::I32(depth),
                label @ ..,
            ] = a
            else {
                return Err(host(
                    "tracked allocation requires Temp, TempJob or Persistent",
                ));
            };
            if *depth < 0
                || !matches!(
                    (has_memory_label, label),
                    (false, []) | (true, [Value::NativeInt(0)])
                )
            {
                return Err(host("unverified tracked memory label"));
            }
            let result = malloc(&e1, vm, &a[..3])?;
            if let Some(Value::NativeInt(address)) = result {
                track(&e1, address as usize)?;
            }
            Ok(result)
        },
    );
    let e = e.clone();
    vm.bind(
        MethodKey::new(OWNER, TRACKED_RELEASE, &["System.Void*", LABEL], true),
        move |vm, a| {
            let [p, Value::I32(allocator @ (TEMP | TEMP_JOB | PERSISTENT))] = a else {
                return Err(host("tracked release requires Temp, TempJob or Persistent"));
            };
            let p = p.as_native_int()? as usize;
            if p != 0 {
                let mut a = lock(&e.collection_memory, "Unity tracked allocations")?;
                if a.labels.get(&p) != Some(allocator) || !a.tracked.contains(&p) {
                    return Err(host("tracked release has no live owned allocation"));
                }
                vm.release_domain_storage(p)?;
                a.forget(p);
            }
            Ok(None)
        },
    );
    true
}

/// Source is an original tracked NativeArray allocation in this world.
/// Never treat the incoming IntPtr as a host pointer.
pub(in crate::native::bind) fn read_mesh_source(
    e: &Engine,
    vm: &mut Runtime,
    source: &Value,
    offset: usize,
    length: usize,
) -> R<Vec<u8>> {
    let base = source.as_native_int()? as usize;
    if !lock(&e.collection_memory, "Unity tracked allocations")?
        .tracked
        .contains(&base)
    {
        return Err(host(
            "Mesh NativeArray source has no live tracked allocation",
        ));
    }
    let extent = offset
        .checked_add(length)
        .ok_or_else(|| host("Mesh NativeArray range overflow"))?;
    let address = base
        .checked_add(offset)
        .ok_or_else(|| host("Mesh NativeArray offset overflow"))?;
    vm.check_owned_guest_range(base, extent)?;
    Ok(vm.read_native(address, length)?)
}

/// Mesh.SetLods(NativeArray, start, ...) passes an already offset pointer.
/// Prove the entire prefix and requested slice belong to one tracked block.
pub(in crate::native::bind) fn read_mesh_slice(
    e: &Engine,
    vm: &mut Runtime,
    source: &Value,
    length: usize,
) -> R<Vec<u8>> {
    let at = source.as_native_int()? as usize;
    let base = lock(&e.collection_memory, "Unity tracked allocations")?
        .tracked
        .iter()
        .copied()
        .filter(|&base| base <= at)
        .max()
        .ok_or_else(|| host("Mesh NativeArray slice has no live tracked owner"))?;
    read_mesh_source(e, vm, &Value::NativeInt(base as isize), at - base, length)
}
