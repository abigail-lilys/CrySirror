// SPDX-License-Identifier: MPL-2.0
use crate::native::{bind, session};
use crysirror_dotnet::clr::{Runtime, Value};
use std::{env, fs, path::PathBuf};

#[test]
fn live_sizes_follow_minor_and_full_sweeps() -> anyhow::Result<()> {
    let mut vm = Runtime::with_game_config(Default::default());
    let initial = vm.heap.managed_allocation_bytes().0;
    let small = vm.string_utf16(vec![97; 32])?;
    let size = vm.heap.managed_allocation_bytes().0 - initial;
    let large = vm.string_utf16(vec![98; 65568])?;
    let both = vm.heap.managed_allocation_bytes().0;
    assert_eq!(both - initial, 2 * size + 131072);
    vm.heap.collect_young(&[Value::Object(large)])?;
    assert!(!vm.heap.is_live(small));
    let after = vm.heap.managed_allocation_bytes();
    assert_eq!(after.0, both - size);
    assert!(after.1 > after.0);
    let next = vm.string_utf16(vec![99; 32])?;
    assert_eq!(vm.heap.managed_allocation_bytes().0, both);
    vm.heap.collect_young(&[])?;
    assert!(!vm.heap.is_live(next));
    assert_eq!(vm.heap.managed_allocation_bytes(), after);
    vm.heap.collect(&[])?;
    let end = vm.heap.managed_allocation_bytes();
    assert_eq!(end.0, initial);
    assert!(end.1 > end.0 && end.1 < after.1);
    Ok(())
}

#[test]
#[ignore = "requires original UnityEngine assemblies and tools/ProfilerMemory.cs"]
fn original_memory_queries() -> anyhow::Result<()> {
    let mut vm = Runtime::with_game_config(Default::default());
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let target = env::var("UNITY_MEMORY_PLATFORM")?.parse::<i32>()?;
    let modular = dir.join("UnityEngine.CoreModule.dll").is_file();
    let modules: &[&str] = if modular {
        &[
            "UnityEngine.SharedInternalsModule.dll",
            "Unity.Scripting.dll",
            "UnityEngine.ScriptingModule.dll",
            "UnityEngine.ManagedKernelModule.dll",
            "UnityEngine.CoreModule.dll",
        ]
    } else {
        &["UnityEngine.dll"]
    };
    for file in modules {
        let file = dir.join(file);
        if file.exists() {
            vm.load_assembly(&fs::read(file)?)?;
        }
    }
    let harness = vm.load_assembly(&fs::read(env::var("UNITY_MEMORY_HARNESS")?)?)?;
    let engine = session::empty_engine_for_target(&version, [64, 64], Some(target));
    bind::install(&mut vm, &engine);
    let call =
        |vm: &mut Runtime, name: &str| vm.invoke_static(harness, "ProfilerMemory", name, &[]);
    let read = |vm: &mut Runtime, name: &str| -> anyhow::Result<i64> {
        let Some(Value::I64(value)) = call(vm, name)? else {
            anyhow::bail!("bad {name} result")
        };
        Ok(value)
    };
    let flags = env::var("UNITY_MEMORY_FLAGS")?;
    let has = |key| flags.split(',').any(|k| k == key);
    let sample = |vm: &mut Runtime| -> anyhow::Result<(i64, i64)> {
        let total = read(vm, "UsedHeap")?;
        if has("HAS_SHORT_HEAP") && !has("LEGACY_SIZES") {
            assert_eq!(read(vm, "ShortHeap")?, total);
        }
        // 3.x exports only usedHeapSize. The next two versions also
        // expose Mono counters, and 4.2 adds the reservation breakdown.
        if !has("HAS_MONO") {
            assert!(version.starts_with("3."));
            return Ok((0, total));
        }
        let used = read(vm, "Used")?;
        let heap = read(vm, "Heap")?;
        assert!(heap >= used && total > used);
        if has("HAS_TOTALS") {
            let allocated = read(vm, "Allocated")?;
            let reserved = read(vm, "Reserved")?;
            let unused = read(vm, "Unused")?;
            assert_eq!(total, allocated);
            assert_eq!(reserved - allocated, unused);
            assert_eq!(heap - used, unused);
        }
        Ok((used, total))
    };
    sample(&mut vm)?;
    vm.collect_garbage()?;
    let base = sample(&mut vm)?;
    call(&mut vm, "Allocate")?;
    let big = sample(&mut vm)?;
    assert!(big.1 - base.1 >= 131072);
    vm.collect_garbage_minor()?;
    let retained = sample(&mut vm)?;
    assert!(retained.1 - base.1 >= 131072);
    if has("HAS_MONO") {
        assert!(retained.0 - base.0 >= 131072);
    }
    let p = vm.allocate_domain_storage(16384, 16)?;
    assert_eq!(sample(&mut vm)?, (retained.0, retained.1 + 16384));
    vm.release_domain_storage(p)?;
    assert_eq!(sample(&mut vm)?, retained);
    call(&mut vm, "Release")?;
    vm.collect_garbage()?;
    let end = sample(&mut vm)?;
    assert!(retained.1 - end.1 >= 131072);
    eprintln!("{version} baseline {base:?}, live {big:?}, promoted {retained:?}, released {end:?}");
    if has("FRAGMENTATION") {
        for _ in 0..12 {
            vm.string_utf16(vec![0xfffd; 7])?;
        }
        vm.collect_garbage()?;
        let free = read(&mut vm, "Fragmentation")?;
        assert!(free > 0, "fragmentation returned {free}");
        eprintln!("{version} free blocks {free}");
    }
    if version == "2019.1.15f1" && target == 19 {
        // Nondevelopment player returns directly. The original managed
        // code rejects a second request while the first stays pending.
        assert_eq!(call(&mut vm, "Duplicate")?, Some(Value::I32(1)));
    }
    Ok(())
}

// Pin the Win64 nondevelopment dispatch and its actual return instruction.
// No player code or resources are included with the harness.
#[test]
#[ignore = "requires 2019.1.15f1 Windows nondevelopment Mono UnityPlayer.dll"]
fn original_2019_1_profiler_dispatch() -> anyhow::Result<()> {
    let image = fs::read(env::var("UNITY_MEMORY_PLAYER")?)?;
    // This image places .text at RVA 0x1000 / file offset 0x400
    // and .rdata at RVA - 0x1400 in the file.
    let target = |site: usize, opcode: &[u8]| {
        let pos = site - 0xc00;
        assert_eq!(&image[pos..pos + opcode.len()], opcode);
        let end = pos + opcode.len() + 4;
        let offset = i32::from_le_bytes(image[end - 4..end].try_into().unwrap());
        (end + 0xc00).checked_add_signed(offset as isize).unwrap()
    };
    for (site, name, entry) in [
        (
            0x9520f0,
            "UnityEngine.Profiling.Memory.Experimental.MemoryProfiler::TakeSnapshotInternal",
            0x94150,
        ),
        (
            0x919964,
            "UnityEngine.Profiling.Profiler::get_usedHeapSizeLong",
            0x91a700,
        ),
        (
            0x9199d6,
            "UnityEngine.Profiling.Profiler::GetTotalAllocatedMemoryLong",
            0x822d70,
        ),
        (
            0x91998a,
            "UnityEngine.Profiling.Profiler::GetMonoHeapSizeLong",
            0x91a630,
        ),
        (
            0x91999d,
            "UnityEngine.Profiling.Profiler::GetMonoUsedSizeLong",
            0x91a640,
        ),
    ] {
        let key = target(site + 7, &[0x48, 0x8d, 0x0d]) - 0x1400;
        assert_eq!(&image[key..key + name.len()], name.as_bytes());
        assert_eq!(image[key + name.len()], 0);
        assert_eq!(target(site, &[0x48, 0x8d, 0x15]), entry);
    }
    assert_eq!(&image[0x93550..0x93553], &[0xc2, 0, 0]); // ret 0
    assert_eq!(target(0x91a700, &[0xe9]), 0x822d70);
    assert_eq!(target(0x91a630, &[0xe9]), 0x8d4e30);
    assert_eq!(target(0x91a640, &[0xe9]), 0x8d4e50);
    Ok(())
}

#[test]
fn fragmentation_counts_free_slots_and_checks_range_before_writing() -> anyhow::Result<()> {
    let mut vm = Runtime::with_game_config(Default::default());
    let p = vm.allocate_domain_storage(512, 16)?;
    for _ in 0..6 {
        vm.string_utf16(vec![97; 2048])?;
    }
    vm.collect_garbage()?;
    let mut blocks = Vec::new();
    vm.heap
        .visit_free_blocks(|bytes, n| blocks.push((bytes, n)));
    let (used, reserved) = vm.heap.managed_allocation_bytes();
    let sum: usize = blocks.iter().map(|&(b, n)| b * n).sum();
    assert_eq!(sum as u64, reserved - used);
    let slot = blocks.iter().find(|&&(_, n)| n == 6).unwrap().0;
    let total = super::fragmentation(&mut vm, 0, 0)?;
    assert!(total >= 6);
    vm.fill_guest_memory(p, 0xff, 512)?;
    assert!(super::fragmentation(&mut vm, p, 129).is_err());
    assert_eq!(vm.read_native(p, 512)?, vec![0xff; 512]);
    assert_eq!(super::fragmentation(&mut vm, p, 128)?, total);
    let bins = vm.read_native(p, 512)?;
    let counts: Vec<_> = bins
        .chunks_exact(4)
        .map(|b| i32::from_le_bytes(b.try_into().unwrap()))
        .collect();
    assert!(counts[slot.ilog2() as usize] >= 6);
    assert!(counts[64..].iter().all(|&n| n == 0));
    assert_eq!(counts.iter().sum::<i32>() as i64, total);
    let next = vm.string_utf16(vec![0; 4096])?;
    assert_eq!(super::fragmentation(&mut vm, p, 1)?, total - 1);
    assert_eq!(vm.read_native(p, 4)?, ((total - 1) as i32).to_le_bytes());
    assert!(vm.heap.is_live(next));
    vm.release_domain_storage(p)?;
    Ok(())
}
