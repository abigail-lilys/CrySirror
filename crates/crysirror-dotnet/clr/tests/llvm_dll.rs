// SPDX-License-Identifier: MPL-2.0
#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
use std::{
    fs,
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};
use unity_clr::{Runtime, Value};

const COUNT: usize = 160;

#[test]
#[ignore = "requires mcs and Apple clang"]
fn dll_compiles_before_first_call_and_reuses_authenticated_pages() {
    if let Some(mode) = std::env::var_os("CRYSIRROR_DLL_TEST_MODE") {
        let mode = mode.to_str().unwrap();
        let mut vm = Runtime::with_game_config(Default::default());
        let path = PathBuf::from(std::env::var_os("HOME").unwrap()).join("Batch.dll");
        let start = Instant::now();
        let asm = vm.load_file(path).unwrap();
        let load = start.elapsed();
        if mode == "disabled" {
            assert!(vm.llvm_stats().is_none());
        } else {
            // No method has run yet. Hot-call promotion cannot pass this check.
            loop {
                let (fresh, hits, bytes, calls, rejects) = vm.llvm_stats().unwrap();
                assert_eq!((calls, rejects), (0, 0));
                if fresh + hits == COUNT {
                    eprintln!(
                        "{mode} load={load:?} ready={:?} fresh={fresh} hits={hits} rx_bytes={bytes}",
                        start.elapsed()
                    );
                    assert_eq!(hits, if mode == "warm" { COUNT } else { 0 });
                    assert!(bytes < COUNT * 16384);
                    break;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(15),
                    "{:?}",
                    vm.llvm_stats()
                );
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        let offset = if mode == "changed" { 901 } else { 900 };
        for i in 0..COUNT {
            let x = i32::MAX - i as i32;
            let y = -132441;
            // The interpreter owns scheduler and GC boundaries. The last
            // call in a quantum may have to execute its IL instead.
            let before = vm.llvm_stats().map(|s| s.3);
            for _ in 0..2 {
                let result = vm
                    .invoke_static(
                        asm,
                        "Batch",
                        &format!("F{i}"),
                        &[Value::I32(x), Value::I32(y)],
                    )
                    .unwrap();
                assert_eq!(
                    result,
                    Some(Value::I32(x.wrapping_add(i as i32 + offset) ^ y))
                );
            }
            if let Some(before) = before {
                assert!(
                    vm.llvm_stats().unwrap().3 > before,
                    "no native invocation for F{i}"
                );
            }
        }
        let native = vm.llvm_stats().map(|s| s.3);
        if let Some(n) = native {
            eprintln!("{mode} native_calls={n} invocations={}", COUNT * 2);
        }
        assert!(
            vm.invoke_static(
                asm,
                "Batch",
                "Checked",
                &[Value::I32(i32::MAX), Value::I32(1)]
            )
            .is_err()
        );
        assert_eq!(
            vm.invoke_static(asm, "Batch", "Generic", &[]).unwrap(),
            Some(Value::I32(18))
        );
        assert_eq!(vm.llvm_stats().map(|s| s.3), native);
        return;
    }
    let dir = std::env::temp_dir().join(format!(
        "crysirror-llvm-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let compile = |offset| {
        let mut src = String::from(
            "public static class Batch { public static int Checked(int x,int y) => checked(x+y); static T Id<T>(T t) => t; public static int Generic() => Id<int>(9)+Id<string>(\"123456789\").Length;",
        );
        for i in 0..COUNT {
            src += &format!(
                "public static int F{i}(int x,int y) => unchecked((x+{})^y);\n",
                i + offset
            );
        }
        fs::write(dir.join("Batch.cs"), src + "}").unwrap();
        assert!(
            Command::new("mcs")
                .current_dir(&dir)
                .args(["-target:library", "-optimize+", "Batch.cs"])
                .status()
                .unwrap()
                .success()
        );
    };
    let run = |mode: &str| {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--ignored",
            "--nocapture",
            "--exact",
            "dll_compiles_before_first_call_and_reuses_authenticated_pages",
        ])
        .env("HOME", &dir)
        .env("CRYSIRROR_DLL_TEST_MODE", mode)
        .env_remove("CRYSIRROR_CLR_LLVM_EAGER")
        .env("CRYSIRROR_CLR_LLVM_CACHE", "1");
        if mode == "disabled" {
            cmd.env("CRYSIRROR_CLR_LLVM_CACHE", "0");
        }
        assert!(cmd.status().unwrap().success(), "{mode}");
    };
    compile(900usize);
    run("disabled");
    run("cold");
    run("warm");
    compile(901usize);
    run("changed");
    fs::remove_dir_all(dir).unwrap();
}
