// SPDX-License-Identifier: MPL-2.0
use std::{fs, path::PathBuf, process::Command};
use unity_clr::{Runtime, Value};

#[test]
#[ignore = "requires mcs and mono, tests LLVM on Apple Silicon"]
fn compiled_methods_match_interpreter() {
    if let Ok(mode) = std::env::var("CRYSIRROR_TEST_METHODS") {
        let path = PathBuf::from(std::env::var_os("HOME").unwrap()).join("Sample.exe");
        let mut config = unity_clr::runtime::RuntimeConfig::default();
        config.gc_stress = mode == "stress";
        let mut vm = Runtime::with_game_config(config);
        let asm = vm.load_file(path).unwrap();
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        if mode == "native" {
            let start = std::time::Instant::now();
            loop {
                let stats = vm.llvm_stats().unwrap();
                if stats.0 + stats.1 >= 4 {
                    break;
                }
                assert!(stats.4 == 0 && start.elapsed().as_secs() < 10, "{stats:?}");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        let mut seen = std::collections::BTreeSet::new();
        let mut steps = vec![];
        let mut run = |name: &str, args: &[Value]| {
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            let native = vm.llvm_stats().map(|s| s.3);
            let result = vm
                .invoke_static(asm, "Sample", name, args)
                .unwrap()
                .unwrap();
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            if mode == "native" && name != "Run" {
                // A call crossing the scheduler quantum must fall back.
                if vm.llvm_stats().unwrap().3 == native.unwrap() + 1 {
                    seen.insert(name.to_owned());
                }
            }
            steps.push(vm.steps_executed());
            result
        };
        let expected = std::env::var("CRYSIRROR_MONO_RESULT")
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(run("Run", &[Value::I32(128)]), Value::I32(expected));
        for (a, b) in [
            (1., 2.),
            (-3., 1.),
            (0., -0.),
            (f32::NAN, 2.),
            (1., f32::from_bits(0x7fc12345)),
            (f32::INFINITY, 1.),
        ] {
            let args = [Value::F32(a), Value::F32(b)];
            let Value::F32(p) = run("Pick", &args) else {
                panic!()
            };
            assert_eq!(p.to_bits(), if a < b { a } else { b }.to_bits());
            assert_eq!(run("Greater", &args), Value::I32((a > b) as i32));
        }
        for (a, b) in [(1., 2.), (16777216., 1.), (-0., -0.)] {
            assert_eq!(
                run("Calc", &[Value::F32(a), Value::F32(b)]),
                Value::F64((a as f64 + b as f64) * b as f64)
            );
        }
        for a in [i32::MIN, 0, 1, i32::MAX] {
            assert_eq!(
                run("Choose", &[Value::I32(a), Value::I32(4)]),
                Value::I32(if a < 0 { 4 } else { a.wrapping_add(4) })
            );
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        if mode == "native" {
            assert_eq!(
                seen.into_iter().collect::<Vec<_>>(),
                ["Calc", "Choose", "Greater", "Pick"]
            );
        }
        assert!(
            vm.invoke_static(asm, "Sample", "Divide", &[Value::I32(1), Value::I32(0)])
                .is_err()
        );
        println!("steps {steps:?}");
        return;
    }
    let dir = std::env::temp_dir().join(format!(
        "crysirror-methods-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("Sample.cs"),
        include_str!("harness/MethodCompilation.cs"),
    )
    .unwrap();
    assert!(
        Command::new("mcs")
            .current_dir(&dir)
            .args(["-optimize+", "Sample.cs"])
            .status()
            .unwrap()
            .success()
    );
    let reference = Command::new("mono")
        .current_dir(&dir)
        .arg("Sample.exe")
        .output()
        .unwrap();
    assert!(reference.status.success());
    let reference = String::from_utf8(reference.stdout).unwrap();
    assert_eq!(reference.trim(), "9408");
    let mut baseline = None;
    for mode in ["interpreter", "native", "stress"] {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--ignored",
            "--exact",
            "compiled_methods_match_interpreter",
            "--nocapture",
        ])
        .env("HOME", &dir)
        .env("CRYSIRROR_TEST_METHODS", mode)
        .env("CRYSIRROR_MONO_RESULT", reference.trim())
        .env("CRYSIRROR_CLR_INIT_REPORT", "1")
        .env(
            "CRYSIRROR_CLR_INITIALIZERS",
            if mode == "interpreter" { "0" } else { "1" },
        )
        .env_remove("CRYSIRROR_CLR_LLVM_EAGER")
        .env("CRYSIRROR_CLR_LLVM_CACHE", "1")
        .env("CRYSIRROR_CLR_LLVM_REPORT", "1")
        .env("CRYSIRROR_CLR_LLVM_REGIONS", "0");
        if mode != "native" {
            cmd.env("CRYSIRROR_CLR_LLVM_CACHE", "0");
        }
        let out = cmd.output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        eprintln!("{mode} {err}");
        assert!(out.status.success(), "{stdout}");
        assert_eq!(err.contains("hits=64"), mode == "native");
        let steps = stdout.lines().find(|l| l.starts_with("steps ")).unwrap();
        assert_eq!(baseline.get_or_insert_with(|| steps.to_owned()), steps);
    }
    fs::remove_dir_all(dir).unwrap();
}
