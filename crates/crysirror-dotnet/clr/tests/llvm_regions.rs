// SPDX-License-Identifier: MPL-2.0
#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
use std::{fs, path::PathBuf, process::Command, time::Duration};
use unity_clr::{Runtime, Value};

#[test]
#[ignore = "requires mcs and Apple clang"]
fn mixed_method_regions() {
    if let Ok(mode) = std::env::var("CRYSIRROR_REGION_TEST") {
        let mut vm = Runtime::with_game_config(Default::default());
        let asm = vm
            .load_file(PathBuf::from(std::env::var_os("HOME").unwrap()).join("Mixed.dll"))
            .unwrap();
        let mut invoke = |name: &str, args: &[Value]| {
            vm.invoke_static(asm, "Mixed", name, args).unwrap().unwrap()
        };
        if mode == "wide" || mode == "disabled" {
            if mode == "wide" {
                std::thread::sleep(Duration::from_millis(150));
            }
            assert_eq!(
                invoke("Wide", &[Value::I64(1 << 41), Value::I64(2)]),
                Value::I64((1 << 42) + 4)
            );
            assert_eq!(
                invoke("Real", &[Value::F32(2.5), Value::F32(3.)]),
                Value::F64(16.5)
            );
            if mode == "wide" {
                // Wide cannot enter an i32 region. Real now runs as a whole
                // float method and must account for exactly one native call.
                assert_eq!(vm.llvm_stats().unwrap().3, 1);
                return;
            }
        }
        for i in 0..64 {
            if i == 1 && mode != "disabled" {
                std::thread::sleep(Duration::from_millis(500));
            }
            for x in [-1_i32, i32::MIN, i32::MAX, 0, 847] {
                let y = i + 31;
                let args = [Value::I32(x), Value::I32(y)];
                let branch = if x < 0 {
                    x.wrapping_mul(17).wrapping_add(y) ^ 23
                } else {
                    x.wrapping_add(y).wrapping_mul(31) ^ y
                };
                let mut result = x;
                for k in 0..7 {
                    result = (result.wrapping_mul(19) ^ k).wrapping_add(y);
                }
                assert_eq!(invoke("Branch", &args), Value::I32(branch));
                assert_eq!(invoke("Loop", &args), Value::I32(result));
                assert_eq!(
                    invoke("Generic", &args),
                    Value::I32((x ^ y).wrapping_mul(67))
                );
                assert_eq!(
                    invoke("Instance", &args),
                    Value::I32(x.wrapping_sub(y).wrapping_mul(71))
                );
            }
        }
        assert!(
            vm.invoke_static(
                asm,
                "Mixed",
                "Checked",
                &[Value::I32(i32::MAX), Value::I32(1)]
            )
            .is_err()
        );
        return;
    }
    let dir = std::env::temp_dir().join(format!(
        "crysirror-mixed-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("Mixed.cs"),
        r#"
public class Mixed {
    static int Source(int x) => x;
    static int Inner<T>(int x,int y) => unchecked((x ^ y)*67);
    public static int Generic(int x,int y) => Inner<string>(x,y);
    int Compute(int x,int y) => unchecked((x-y)*71);
    public static int Instance(int x,int y) => new Mixed().Compute(x,y);
    public static long Wide(long x,long y) => (x+y)*y;
    public static float Real(float x,float y) => (x+y)*y;
    public static int Branch(int x,int y) {
        if(x<0) return unchecked((Source(x)*17+y)^23);
        return unchecked(((x+y)*31)^y);
    }
    public static int Loop(int x,int y) {
        for(int k=0; k<7; ++k) x=unchecked(((x*19)^k)+y);
        return x;
    }
    public static int Checked(int x,int y) => checked((x+y)*3);
}"#,
    )
    .unwrap();
    assert!(
        Command::new("mcs")
            .current_dir(&dir)
            .args(["-target:library", "-optimize+", "Mixed.cs"])
            .status()
            .unwrap()
            .success()
    );
    for mode in ["disabled", "cold", "warm", "wide"] {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--ignored",
            "--exact",
            "mixed_method_regions",
            "--nocapture",
        ])
        .env("HOME", &dir)
        .env("CRYSIRROR_REGION_TEST", mode)
        .env_remove("CRYSIRROR_CLR_LLVM_EAGER")
        .env_remove("CRYSIRROR_CLR_LLVM_REGIONS")
        .env("CRYSIRROR_CLR_LLVM_CACHE", "1")
        .env("CRYSIRROR_CLR_LLVM_REPORT", "1");
        if mode == "disabled" {
            cmd.env("CRYSIRROR_CLR_LLVM_CACHE", "0");
        }
        let out = cmd.output().unwrap();
        let msg = String::from_utf8_lossy(&out.stderr);
        eprintln!("{mode} {msg}");
        assert!(out.status.success(), "{msg}");
        if mode == "disabled" {
            assert!(!msg.contains("CLR LLVM regions:"));
            continue;
        }
        let stats = msg
            .lines()
            .find(|line| line.starts_with("CLR LLVM regions:"))
            .unwrap();
        let field = |name: &str| {
            stats
                .split_whitespace()
                .find_map(|kv| kv.strip_prefix(name))
                .unwrap()
                .parse::<u64>()
                .unwrap()
        };
        if mode == "wide" {
            assert_eq!(field("calls="), 0);
            assert_eq!(field("ready="), field("shapes="));
            continue;
        }
        assert!(field("calls=") > 2000);
        // Real migrated out of the mixed tier. Require its installed page
        // as well as the five remaining methods with compiled regions.
        let whole = msg.lines().find(|s| s.starts_with("CLR LLVM:")).unwrap();
        assert!(whole.contains(if mode=="cold" { "compiled=1 hits=0" } else { "compiled=0 hits=1" }),"{whole}");
        assert!(field("mixed_methods=") >= 5);
        assert_eq!(field("ready="), field("shapes="));
        assert_eq!(
            field("hits="),
            if mode == "cold" { 0 } else { field("ready=") }
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires UNITY_MODULES_2018, mcs, mono and Apple clang"]
fn unity_vector_hash_runs_original_il_with_compiled_regions() {
    let modules = PathBuf::from(std::env::var_os("UNITY_MODULES_2018").unwrap());
    if let Some(path) = std::env::var_os("CRYSIRROR_VECTOR_TEST") {
        let mut vm = Runtime::with_game_config(Default::default());
        for name in [
            "mscorlib",
            "System",
            "UnityEngine",
            "UnityEngine.SharedInternalsModule",
            "UnityEngine.CoreModule",
        ] {
            vm.load_file(modules.join(format!("{name}.dll"))).unwrap();
        }
        let asm = vm.load_file(PathBuf::from(path)).unwrap();
        if vm.llvm_stats().is_some() {
            std::thread::sleep(Duration::from_millis(400));
        }
        for i in 0..48_i32 {
            let x = i.wrapping_mul(0x12491249);
            let y = -i;
            let z = i32::MIN + i;
            let result = vm
                .invoke_static(
                    asm,
                    "Probe",
                    "Hash",
                    &[Value::I32(x), Value::I32(y), Value::I32(z)],
                )
                .unwrap();
            assert_eq!(result, Some(Value::I32(x ^ (y << 2) ^ (z >> 2))));
        }
        return;
    }
    let dir = std::env::temp_dir().join(format!(
        "crysirror-vector-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    // Hash contains no arithmetic. Shift/XOR must come from CoreModule.
    fs::write(
        dir.join("Probe.cs"),
        r#"
public class Probe {
    public static int Hash(int x,int y,int z) => new UnityEngine.Vector3Int(x,y,z).GetHashCode();
    public static int Main() {
        for (int i=0; i<48; i++) {
            int x=unchecked(i*0x12491249), y=-i, z=int.MinValue+i;
            if(Hash(x,y,z)!=(x^(y<<2)^(z>>2))) return 1;
        }
        return 0;
    }
}"#,
    )
    .unwrap();
    assert!(
        Command::new("mcs")
            .current_dir(&dir)
            .arg(format!(
                "-r:{}",
                modules.join("UnityEngine.CoreModule.dll").display()
            ))
            .args(["-optimize+", "Probe.cs"])
            .status()
            .unwrap()
            .success()
    );
    // Keep Mono's own corlib. Setting MONO_PATH to Managed would also
    // substitute the player's incompatible mscorlib into the reference VM.
    for name in [
        "UnityEngine.CoreModule.dll",
        "UnityEngine.SharedInternalsModule.dll",
    ] {
        std::os::unix::fs::symlink(modules.join(name), dir.join(name)).unwrap();
    }
    assert!(
        Command::new("mono")
            .current_dir(&dir)
            .env_remove("MONO_PATH")
            .arg("Probe.exe")
            .status()
            .unwrap()
            .success()
    );
    for enabled in [false, true] {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--ignored",
            "--exact",
            "unity_vector_hash_runs_original_il_with_compiled_regions",
            "--nocapture",
        ])
        .env("CRYSIRROR_VECTOR_TEST", dir.join("Probe.exe"))
        .env_remove("CRYSIRROR_CLR_LLVM_EAGER")
        .env_remove("CRYSIRROR_CLR_LLVM_REGIONS")
        .env("CRYSIRROR_CLR_LLVM_CACHE", dir.join("cache"))
        .env("CRYSIRROR_CLR_LLVM_REPORT", "1");
        if !enabled {
            cmd.env("CRYSIRROR_CLR_LLVM_CACHE", "0");
        }
        let out = cmd.output().unwrap();
        let msg = String::from_utf8_lossy(&out.stderr);
        eprintln!("{msg}");
        assert!(out.status.success(), "{msg}");
        if enabled {
            let line = msg
                .lines()
                .find(|s| s.starts_with("CLR LLVM regions:"))
                .unwrap();
            let calls = line
                .split_whitespace()
                .find_map(|s| s.strip_prefix("calls="))
                .unwrap()
                .parse::<usize>()
                .unwrap();
            assert!(calls >= 48, "{line}");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
