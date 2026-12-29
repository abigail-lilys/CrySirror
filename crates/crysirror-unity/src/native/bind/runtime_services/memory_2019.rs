// SPDX-License-Identifier: MPL-2.0
//! KKS Unity 2019.4 Baselib heap and aligned heap. Page state and
//! registered network buffers are distinct native ABIs.
use super::*;
use std::sync::{Arc, Mutex};

const OWNER: &str = "Unity.Baselib.LowLevel.Binding";
const HEAP_ALIGNMENT: usize = 16;

#[derive(Clone, Copy, Debug)]
struct Block {
    size: usize,
    aligned: bool,
}
#[derive(Default)]
struct Heap {
    live: BTreeMap<usize, Block>,
}
impl Heap {
    fn allocate(
        &mut self,
        vm: &mut Runtime,
        size: usize,
        alignment: usize,
        aligned: bool,
    ) -> R<usize> {
        // Retail alloc(0) always obtains a non-null minimum allocation.
        let ptr = vm.allocate_domain_storage(size.max(1), alignment)?;
        self.live.insert(ptr, Block { size, aligned });
        Ok(ptr)
    }
    fn find(&self, ptr: usize, aligned: bool) -> R<Block> {
        let b = *self
            .live
            .get(&ptr)
            .ok_or_else(|| host("Baselib heap requires a live allocation base"))?;
        if b.aligned != aligned {
            return Err(host("Baselib allocation family mismatch"));
        }
        Ok(b)
    }
    fn free(&mut self, vm: &mut Runtime, ptr: usize, aligned: bool) -> R<()> {
        if ptr != 0 {
            self.find(ptr, aligned)?;
            vm.release_domain_storage(ptr)?;
            self.live.remove(&ptr);
        }
        Ok(())
    }
    fn reallocate(
        &mut self,
        vm: &mut Runtime,
        ptr: usize,
        size: usize,
        alignment: usize,
        aligned: bool,
    ) -> R<usize> {
        if ptr == 0 {
            return self.allocate(vm, size, alignment, aligned);
        }
        let previous = self.find(ptr, aligned)?;
        let next = self.allocate(vm, size, alignment, aligned)?;
        if let Err(err) = vm.move_guest_memory(next, ptr, size.min(previous.size)) {
            self.free(vm, next, aligned)?;
            return Err(err);
        }
        self.free(vm, ptr, aligned)?;
        Ok(next)
    }
}

fn requested_alignment(arg: &Value) -> R<usize> {
    let alignment = arg.as_native_int()? as usize;
    if !(8..=65536).contains(&alignment) || !alignment.is_power_of_two() {
        // The Windows retail path invokes a process-fatal InvalidAlignment.
        // Reject at the VM boundary without terminating the whole host.
        return Err(host(
            "Baselib InvalidAlignment: expected a power of two from 8 to 65536",
        ));
    }
    Ok(alignment)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2019, 1) {
        return;
    }
    // Keep ownership with this binding set/CLR domain, never with native
    // player objects or a global registry shared among runtimes.
    let state = Arc::new(Mutex::new(Heap::default()));
    for (aligned, alloc, realloc, free) in [
        (
            false,
            "Baselib_Memory_Allocate",
            "Baselib_Memory_Reallocate",
            "Baselib_Memory_Free",
        ),
        (
            true,
            "Baselib_Memory_AlignedAllocate",
            "Baselib_Memory_AlignedReallocate",
            "Baselib_Memory_AlignedFree",
        ),
    ] {
        let service = state.clone();
        on(
            vm,
            e,
            OWNER,
            &[alloc],
            1 + usize::from(aligned),
            true,
            move |_, vm, args| {
                let align = if aligned {
                    requested_alignment(&args[1])?
                } else {
                    HEAP_ALIGNMENT
                };
                let size = args[0].as_native_int()? as usize;
                let addr = crate::native::lock(&service, "Baselib heap")?
                    .allocate(vm, size, align, aligned)?;
                Ok(Some(Value::NativeInt(addr as isize)))
            },
        );
        let service = state.clone();
        on(
            vm,
            e,
            OWNER,
            &[realloc],
            2 + usize::from(aligned),
            true,
            move |_, vm, args| {
                let align = if aligned {
                    requested_alignment(&args[2])?
                } else {
                    HEAP_ALIGNMENT
                };
                let addr = args[0].as_native_int()? as usize;
                let size = args[1].as_native_int()? as usize;
                let addr = crate::native::lock(&service, "Baselib heap")?
                    .reallocate(vm, addr, size, align, aligned)?;
                Ok(Some(Value::NativeInt(addr as isize)))
            },
        );
        let service = state.clone();
        on(vm, e, OWNER, &[free], 1, true, move |_, vm, args| {
            let addr = args[0].as_native_int()? as usize;
            crate::native::lock(&service, "Baselib heap")?.free(vm, addr, aligned)?;
            Ok(None)
        });
    }
}

#[test]
#[ignore = "requires installed KKS 2019.4.9f1 CoreModule"]
fn installed_kks_2019_baselib_heap() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = crate::native::session::empty_engine("2019.4.9f1", [640, 480]);
    crate::native::bind::install(&mut vm, &e);
    let call = |vm: &mut Runtime, name, args: &[isize]| {
        let args: Vec<_> = args.iter().copied().map(Value::NativeInt).collect();
        vm.invoke_static(core, OWNER, name, &args)
    };
    let local = vm.allocate_domain_storage(8, 16)?;
    assert!(
        call(&mut vm, "Baselib_Memory_Free", &[local as isize]).is_err(),
        "the guest heap cannot free adapter domain storage outside its own registry"
    );
    let ptr = call(&mut vm, "Baselib_Memory_Allocate", &[8])?
        .unwrap()
        .as_native_int()?;
    vm.write_native(ptr as usize, &[0, 1, 2, 3, 4, 5, 6, 7])?;
    assert!(call(&mut vm, "Baselib_Memory_AlignedFree", &[ptr]).is_err());
    assert!(call(&mut vm, "Baselib_Memory_Free", &[ptr + 1]).is_err());
    let grown = call(&mut vm, "Baselib_Memory_Reallocate", &[ptr, 127])?
        .unwrap()
        .as_native_int()?;
    assert_eq!(vm.read_native(grown as usize, 8)?, [0, 1, 2, 3, 4, 5, 6, 7]);
    assert!(vm.read_native(ptr as usize, 1).is_err());
    let shrunk = call(&mut vm, "Baselib_Memory_Reallocate", &[grown, 3])?
        .unwrap()
        .as_native_int()?;
    assert_eq!(vm.read_native(shrunk as usize, 3)?, [0, 1, 2]);
    let zero = call(&mut vm, "Baselib_Memory_Reallocate", &[shrunk, 0])?
        .unwrap()
        .as_native_int()?;
    assert_ne!(zero, 0);
    call(&mut vm, "Baselib_Memory_Free", &[zero])?;
    call(&mut vm, "Baselib_Memory_Free", &[0])?;
    call(&mut vm, "Baselib_Memory_AlignedFree", &[0])?;
    assert!(call(&mut vm, "Baselib_Memory_AlignedAllocate", &[1, 24]).is_err());
    assert!(call(&mut vm, "Baselib_Memory_AlignedAllocate", &[1, 131072]).is_err());
    let p = call(&mut vm, "Baselib_Memory_AlignedAllocate", &[16, 64])?
        .unwrap()
        .as_native_int()?;
    assert_eq!(p % 64, 0);
    vm.write_native(p as usize, &[12, 8, 44])?;
    let q = call(&mut vm, "Baselib_Memory_AlignedReallocate", &[p, 45, 4096])?
        .unwrap()
        .as_native_int()?;
    assert_eq!(q % 4096, 0);
    assert_eq!(vm.read_native(q as usize, 3)?, [12, 8, 44]);
    call(&mut vm, "Baselib_Memory_AlignedFree", &[q])?;
    assert!(vm.read_native(q as usize, 1).is_err());
    vm.release_domain_storage(local)?;
    Ok(())
}
