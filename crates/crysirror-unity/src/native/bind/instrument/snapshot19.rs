// SPDX-License-Identifier: MPL-2.0
//! Nondevelopment Win64 Mono players from Windows Mono Support.
//! UnityPlayer.dll 2019.2.23f1 (87f4fccf3219) RVA 910170 registers
//! TakeSnapshotInternal at 90130. 2019.3.17f1 (3146848a1e9d) RVA
//! 92bd44 registers StartOperation at 86660. Both are c2 00 00 (ret 0).
//! Neither dispatches a snapshot, a screenshot, nor a completion callback.
//! The original CIL owns the pending delegate and cancels duplicate requests.
use super::{Runtime, Shared, on};
use crate::native::bind::matches_static_icall;
use crysirror_dotnet::clr::metadata::TypeSig;

const OWNER: &str = "UnityEngine.Profiling.Memory.Experimental.MemoryProfiler";

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.build_target != Some(19) {
        return;
    }
    let (mvid, name, signature): (_, _, &[TypeSig]) = match e.unity_version.as_str() {
        "2019.2.23f1" => (
            [
                0xc4, 0xcb, 0x89, 0xef, 0xe0, 0xcc, 0xe3, 0x41, 0x9c, 0x2f, 0xed, 0x2f, 0x35, 0x7f,
                0x37, 0x91,
            ],
            "TakeSnapshotInternal",
            &[TypeSig::String, TypeSig::U4],
        ),
        "2019.3.17f1" => (
            [
                0x8b, 0x60, 0xed, 0x22, 0x6e, 0xf7, 0xe3, 0x4c, 0x8f, 0xba, 0xb8, 0xbd, 0xcf, 0xdd,
                0xae, 0x6d,
            ],
            "StartOperation",
            &[TypeSig::U4, TypeSig::Bool, TypeSig::String],
        ),
        _ => return,
    };
    let arity = signature.len();
    let verified = vm.assemblies().any(|(module, asm)| {
        asm.module_name == "UnityEngine.CoreModule.dll"
            && asm.module_version_id == mvid
            && vm
                .find_method(module, OWNER, name, arity)
                .and_then(|h| asm.method(h.token))
                .is_ok_and(|m| matches_static_icall(m, signature, &TypeSig::Void))
    });
    if verified && !vm.has_any_binding(OWNER, name, arity, true) {
        on(vm, e, OWNER, &[name], arity, true, |_, _, _| Ok(None));
    }
}

#[test]
#[ignore = "requires original 2019.2/3 Mono CoreModule and tools/ProfilerMemory.cs with SNAPSHOT_2019_1"]
fn original_2019_snapshot_pending_and_cancellation() -> anyhow::Result<()> {
    use crate::native::{bind, session::empty_engine_for_target};
    use crysirror_dotnet::clr::Value;
    use std::{env, fs, path::PathBuf};
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&fs::read(
        dir.join("UnityEngine.SharedInternalsModule.dll"),
    )?)?;
    let module = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let harness = vm.load_assembly(&fs::read(env::var("UNITY_MEMORY_HARNESS")?)?)?;
    let (name, n, other) = match version.as_str() {
        "2019.2.23f1" => ("TakeSnapshotInternal", 2, "2019.3.17f1"),
        "2019.3.17f1" => ("StartOperation", 3, "2019.2.23f1"),
        _ => anyhow::bail!("wrong Unity version"),
    };
    for (v, target) in [(version.as_str(), 5), (other, 19)] {
        install(&mut vm, &empty_engine_for_target(v, [64, 64], Some(target)));
        assert!(!vm.has_any_binding(OWNER, "TakeSnapshotInternal", 2, true));
        assert!(!vm.has_any_binding(OWNER, "StartOperation", 3, true));
    }
    let e = empty_engine_for_target(&version, [64, 64], Some(19));
    bind::install(&mut vm, &e);
    assert!(vm.has_any_binding(OWNER, name, n, true));
    let take = vm.find_method(module, OWNER, "TakeSnapshot", 3)?;
    assert!(vm.assembly(module)?.method(take.token)?.body.is_some());
    let duplicate =
        |vm: &mut Runtime| vm.invoke_static(harness, "ProfilerMemory", "Duplicate", &[]);
    // Duplicate returns 100 * first + second. A cancellation passes false
    // and the path of the rejected request. No native completion for a.snap.
    assert_eq!(duplicate(&mut vm)?, Some(Value::I32(1)));
    vm.collect_garbage()?;
    assert_eq!(duplicate(&mut vm)?, Some(Value::I32(102)));
    // Probe the original managed finalizer explicitly. It must still hold
    // the first delegate, clear it before calling it and ignore a second
    // completion. The next a.snap can then become pending again.
    for result in [1, 0] {
        let path = Value::Object(vm.string("a.snap")?);
        assert_eq!(
            vm.invoke_static(
                module,
                OWNER,
                "FinalizeSnapshot",
                &[path, Value::I32(result)]
            )?,
            None
        );
    }
    assert_eq!(duplicate(&mut vm)?, Some(Value::I32(1103)));
    Ok(())
}

#[test]
#[ignore = "requires original Win64 nondevelopment UnityPlayer.dll in UNITY_MEMORY_PLAYER"]
fn original_2019_snapshot_pe_registration() -> anyhow::Result<()> {
    use std::{env, fs};
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let (site, name, function) = match version.as_str() {
        "2019.2.23f1" => (0x910170, "TakeSnapshotInternal", 0x90130),
        "2019.3.17f1" => (0x92bd44, "StartOperation", 0x86660),
        _ => anyhow::bail!("wrong Unity version"),
    };
    let bytes = fs::read(env::var("UNITY_MEMORY_PLAYER")?)?;
    // Both exact images map .text at file offset RVA - C00 and
    // .rdata at RVA - 1600. Follow the two RIP-relative LEAs.
    let lea = |rva: usize, modrm: u8| {
        let at = rva - 0xc00;
        assert_eq!(&bytes[at..at + 3], &[0x48, 0x8d, modrm]);
        let disp = i32::from_le_bytes(bytes[at + 3..at + 7].try_into().unwrap());
        (rva + 7).checked_add_signed(disp as isize).unwrap()
    };
    let key = lea(site + 7, 0x0d) - 0x1600;
    let label = format!("{OWNER}::{name}\0");
    assert_eq!(&bytes[key..key + label.len()], label.as_bytes());
    assert_eq!(lea(site, 0x15), function);
    let offset = function - 0xc00;
    assert_eq!(&bytes[offset..offset + 3], &[0xc2, 0, 0]);
    Ok(())
}
