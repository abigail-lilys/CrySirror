// SPDX-License-Identifier: MPL-2.0
#![cfg(all(feature = "runtime", target_os = "macos", target_arch = "aarch64"))]
use crysirror_il2cpp::{
    code::Architecture,
    native_image::{ImageRuntime, Primitive, StaticSignature, lift_for},
};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};
use unity_clr::{MethodHandle, Runtime, Value};

const ENV: &str = "CRYSIRROR_CLR_LLVM_CACHE";
const CHILD: &str = "CRYSIRROR_LLVM_HARNESS";

fn exercise(
    vm: &mut Runtime,
    m: &MethodHandle,
    rows: &[([i32; 4], i32)],
    arity: usize,
    mode: &str,
) {
    let invoke = |vm: &mut Runtime, i: usize| {
        let (input, expected) = rows[i % rows.len()];
        let args = input.map(Value::I32);
        assert_eq!(
            vm.invoke(m.clone(), &args[..arity]).unwrap(),
            Some(Value::I32(expected))
        );
        vm.steps_executed()
    };
    let start = Instant::now();
    let steps = invoke(vm, 0);
    for i in 1..128 {
        assert_eq!(invoke(vm, i), steps);
    }
    let enabled = !matches!(mode, "base" | "invalid");
    if mode == "base" {
        assert!(vm.llvm_stats().is_none());
    }
    if enabled {
        loop {
            let (fresh, hit, bytes, _, reject) = vm.llvm_stats().unwrap();
            assert_eq!(reject, 0);
            if fresh + hit == 1 {
                assert_eq!(hit, usize::from(matches!(mode, "warm" | "default-warm")));
                assert!(bytes >= 4096);
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "no LLVM result");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let ready = start.elapsed();
    let mut samples = Vec::new();
    for _ in 0..21 {
        let begin = Instant::now();
        for i in 0..4096 {
            assert_eq!(invoke(vm, i), steps);
        }
        samples.push(begin.elapsed().as_nanos() / 4096);
    }
    samples.sort();
    eprintln!(
        "{mode}: ready={ready:?} median={} ns/call p95_batch={} steps={steps}",
        samples[10], samples[19]
    );
    if enabled {
        assert!(vm.llvm_stats().unwrap().3 > 10000);
    }
    let calls = vm.llvm_stats().map(|s| s.3);
    vm.config.max_steps = Some(steps - 1);
    assert!(
        vm.invoke(m.clone(), &rows[0].0.map(Value::I32)[..arity])
            .is_err()
    );
    assert_eq!(calls, vm.llvm_stats().map(|s| s.3));
    vm.config.max_steps = None;
}

fn native(mode: &str, arch: Architecture) {
    let bytes: &[u8] = match arch {
        Architecture::X86 => &[0x8b, 0x44, 0x24, 4, 0x6b, 0xc0, 0xfe, 0x83, 0xc0, 7, 0xc3],
        Architecture::Amd64 => &[0x8b, 0xc1, 0x6b, 0xc0, 0xfe, 0x83, 0xc0, 7, 0xc3],
    };
    let sig = StaticSignature {
        result: Primitive::I32,
        parameters: vec![Primitive::I32],
    };
    let mut image = ImageRuntime::new(Default::default());
    let lifted = lift_for(arch, bytes, 0x400000, 0x1300, &sig).unwrap();
    let handle = image
        .install(&sig, lifted, |_, _| panic!("no image accesses"))
        .unwrap();
    let shared = image.shared_runtime();
    let mut vm = shared.lock().unwrap();
    vm.llvm_image(bytes, if mode == "metadata" { b"v31" } else { b"v29" });
    vm.llvm_origin(&handle, "Synthetic.dll", 0x06000001, 0x1300);
    let rows = [0, 1, -1, i32::MIN, i32::MAX, 0x317568]
        .map(|a| ([a, 0, 0, 0], a.wrapping_mul(-2).wrapping_add(7)));
    eprintln!("{arch:?}");
    exercise(&mut vm, &handle, &rows, 1, mode);
}

fn managed(mode: &str) {
    let bytes = fs::read(std::env::var_os("LLVM_LEAF_DLL").unwrap()).unwrap();
    let reference = fs::read_to_string(std::env::var_os("LLVM_LEAF_REF").unwrap()).unwrap();
    let rows: Vec<_> = reference
        .lines()
        .map(|s| {
            let mut n = s.split_whitespace().map(|x| x.parse::<i32>().unwrap());
            (
                std::array::from_fn(|_| n.next().unwrap()),
                n.next().unwrap(),
            )
        })
        .collect();
    assert_eq!(rows.len(), 512);
    let mut vm = Runtime::with_game_config(Default::default());
    let id = vm.load_assembly(&bytes).unwrap();
    let m = vm.find_method(id, "LlvmLeaf", "Mix", 4).unwrap();
    exercise(&mut vm, &m, &rows, 4, mode);
    let before = vm.llvm_stats().map(|s| s.3);
    for _ in 0..128 {
        assert!(
            vm.invoke_static(
                id,
                "LlvmLeaf",
                "Checked",
                &[Value::I32(i32::MAX), Value::I32(1)]
            )
            .is_err()
        );
    }
    assert_eq!(vm.llvm_stats().map(|s| s.3), before);
}

fn run(test: &str, root: &Path, mode: &str) {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--ignored", "--exact", test, "--nocapture"])
        .env(CHILD, mode)
        .env_remove(ENV);
    match mode {
        "base" => {
            cmd.env("HOME", root).env(ENV, "0");
        }
        "default-cold" | "default-warm" => {
            cmd.env("HOME", root).env(ENV, "1");
        }
        _ => {
            cmd.env(ENV, root);
        }
    }
    assert!(cmd.status().unwrap().success(), "{test} {mode}");
}

fn harness(test: &str, cil: bool) {
    if let Ok(mode) = std::env::var(CHILD) {
        if mode.starts_with("default-") {
            assert_eq!(std::env::var_os(ENV).unwrap(), "1");
        }
        if cil {
            managed(&mode);
        } else {
            native(&mode, Architecture::X86);
            native(&mode, Architecture::Amd64);
        }
        return;
    }
    let temp = std::env::temp_dir().join(format!(
        "{test}-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&temp).unwrap();
    let default_root = temp.join("Library/Caches/CrySirror/llvm-v1");
    run(test, &temp, "base");
    assert!(!default_root.exists());
    run(test, &temp, "default-cold");
    assert!(default_root.join("host.key").is_file());
    run(test, &temp, "default-warm");
    let root = temp.join("cache");
    run(test, &root, "cold");
    run(test, &root, "warm");
    for e in fs::read_dir(&root).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "leaf") {
            let mut code = fs::read(&p).unwrap();
            code[64] ^= 1;
            fs::write(&p, code).unwrap();
        }
    }
    run(test, &root, "corrupt");
    if !cil {
        run(test, &root, "metadata");
    }
    run(test, &root.join("host.key"), "invalid");
    fs::remove_dir_all(temp).unwrap();
}

#[test]
#[ignore = "requires system clang and executable mappings"]
fn lifted_integer_leaves() {
    harness("lifted_integer_leaves", false);
}

#[test]
#[ignore = "requires LLVM_LEAF_DLL and LLVM_LEAF_REF from .NET 8 and system clang"]
fn managed_integer_leaves() {
    harness("managed_integer_leaves", true);
}
