// SPDX-License-Identifier: MPL-2.0
//! 5.6.7f1 Win64 Create/Release 49f0e0/49f150, UseSecondaryVersion
//! 49f200, BumpSecondaryVersion 49e6b0. Managed checks dereference the
//! version word in IL. Keep these two words addressable even after release,
//! recycling the slot with a different generation like the player's pool.
use super::super::{extras::put_fields, physics::member};
use super::{HashSet, Runtime, Shared, Value, lock, on};
use crysirror_dotnet::clr::Error;

#[derive(Default)]
pub(super) struct Pool {
    active: HashSet<usize>,
    free: Vec<usize>,
}

fn invalid() -> Error {
    Error::Managed {
        type_name: "System.InvalidOperationException".into(),
        message: "The native container is no longer valid for this operation.".into(),
        stack_trace: vec![],
    }
}

const TY: &str = "UnityEngine.AtomicSafetyHandle";

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, TY, &["Create_Injected"], 1, true, |e, vm, a| {
        let pool = &mut lock(&e.collection_memory, "Unity allocations")?.safety56;
        let p = if let Some(p) = pool.free.pop() {
            p
        } else {
            let p = vm.allocate_domain_storage(8, 8)?;
            vm.write_native(p, &[0; 8])?;
            p
        };
        let version = i32::from_le_bytes(vm.read_native(p, 4)?.try_into().unwrap());
        if let Err(err) = put_fields(
            vm,
            &a[0],
            &[
                ("versionNode", Value::NativeInt(p as isize)),
                ("version", Value::I32(version)),
            ],
        ) {
            pool.free.push(p);
            return Err(err);
        }
        pool.active.insert(p);
        Ok(None)
    });
    for name in [
        "PrepareUndisposable",
        "UseSecondaryVersion",
        "BumpSecondaryVersion",
        "Release_Injected",
        "EnforceAllBufferJobsHaveCompletedAndRelease_Injected",
        "CheckDeallocateAndThrow_Injected",
        "CheckReadAndThrowNoEarlyOut_Injected",
        "CheckWriteAndThrowNoEarlyOut_Injected",
    ] {
        on(vm, e, TY, &[name], 1, true, move |e, vm, a| {
            let version = member(vm, &a[0], "version")?.as_i32()?;
            if name == "PrepareUndisposable" {
                put_fields(vm, &a[0], &[("version", Value::I32(version | 4))])?;
                return Ok(None);
            }
            let ptr = member(vm, &a[0], "versionNode")?.as_native_int()? as usize;
            let base = ptr & !4;
            let pool = &mut lock(&e.collection_memory, "Unity allocations")?.safety56;
            if !pool.active.contains(&base) {
                return Err(invalid());
            }
            let bytes = vm.read_native(base, 8)?;
            let first = i32::from_le_bytes(bytes[..4].try_into().unwrap());
            let second = i32::from_le_bytes(bytes[4..].try_into().unwrap());
            let current = if ptr == base { first } else { second };
            match name {
                "CheckReadAndThrowNoEarlyOut_Injected"
                    if version & 1 != 0 || current & !2 == version =>
                {
                    ()
                }
                "CheckWriteAndThrowNoEarlyOut_Injected"
                    if version & 2 != 0 || current & !1 == version =>
                {
                    ()
                }
                "CheckDeallocateAndThrow_Injected"
                    if version & 4 == 0 && current & !4 == version =>
                {
                    ()
                }
                "UseSecondaryVersion" if (current ^ version) & !3 == 0 => {
                    put_fields(
                        vm,
                        &a[0],
                        &[
                            ("versionNode", Value::NativeInt((base + 4) as isize)),
                            ("version", Value::I32(second)),
                        ],
                    )?;
                }
                "BumpSecondaryVersion" if ptr == base && (current ^ version) & !3 == 0 => {
                    vm.write_native(base + 4, &second.wrapping_add(8).to_le_bytes())?;
                }
                "Release_Injected" | "EnforceAllBufferJobsHaveCompletedAndRelease_Injected"
                    if (current ^ version) & !3 == 0 =>
                {
                    let mut buf = [0; 8];
                    buf[..4].copy_from_slice(&(first & !3).wrapping_add(8).to_le_bytes());
                    buf[4..].copy_from_slice(
                        &(second & !3)
                            .wrapping_add(8)
                            .wrapping_add(second)
                            .to_le_bytes(),
                    );
                    vm.write_native(base, &buf)?;
                    pool.active.remove(&base);
                    pool.free.push(base);
                }
                _ => return Err(invalid()),
            }
            Ok(None)
        });
    }
}
