// SPDX-License-Identifier: MPL-2.0
#![cfg(all(
    any(target_arch = "aarch64", target_arch = "x86_64"),
    any(
        target_os = "macos",
        target_os = "windows",
        target_os = "linux",
        target_os = "android"
    )
))]
const DISK: bool = cfg!(all(target_os = "macos", target_arch = "aarch64"));
use std::{fs, path::PathBuf, process::Command};
use unity_clr::{Runtime, Value};

#[test]
#[ignore = "requires mcs and mono"]
fn native_frames_match_reference() {
    if let Ok(mode) = std::env::var("CLR_BASELINE_TEST") {
        let mut config = unity_clr::runtime::RuntimeConfig::default();
        config.gc_stress = mode == "stress";
        if mode.starts_with("limit") {
            config.max_steps = Some(87);
        }
        let mut vm = Runtime::with_game_config(config);
        let asm = vm
            .load_file(PathBuf::from(std::env::var_os("HOME").unwrap()).join("Program.exe"))
            .unwrap();
        let result = vm.invoke_static(asm, "Program", "Run", &[Value::I32(31)]);
        if mode.starts_with("limit") {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("instruction budget exhausted")
            );
        } else {
            let Some(Value::I32(v)) = result.unwrap() else {
                panic!("missing result")
            };
            assert_eq!(v.to_string(), std::env::var("CLR_REFERENCE").unwrap());
        }
        println!("managed steps {}", vm.total_steps());
        return;
    }
    let root = std::env::temp_dir().join(format!(
        "clr-baseline-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    fs::write(
        root.join("Program.cs"),
        r#"
using System;
interface ICalc { int Next(int i); }
class Counter: ICalc {
    public int total;
    public int Next(int i) {
        switch(i%6) {
        case 0: return total+=2;
        case 1: return total-=7;
        case 2: return total^=i;
        case 3: return total+=i;
        case 4: return total^=0x52;
        default: return ++total;
        }
    }
}
class Program {
    struct Item { public int X, Y, Z; }
    sealed class Record {
        Item Value { get; set; }
        public unsafe int RoundTrip(int seed) {
            Item* values = stackalloc Item[2];
            int n = 0;
            for (int i = 0; i < 12; i++) {
                Value = new Item { X = seed + i, Y = seed - i, Z = n };
                values[i & 1] = Value;
                Item copy = values[i & 1];
                copy.Z++;
                n += copy.X ^ copy.Y ^ copy.Z ^ Value.Z ^ sizeof(Item);
            }
            return n;
        }
    }
    static T Get<T>(T[] values,int index) {return values[index];}
    static int Sum(int seed,__arglist) {
        ArgIterator it=new ArgIterator(__arglist);
        while (it.GetRemainingCount()>0) {
            object x=TypedReference.ToObject(it.GetNextArg());
            if (x is int) seed+=(int)x;
            else if(x is string) seed+=((string)x).Length;
            else seed-=(int)(long)x;
        }
        return seed;
    }
    public static int Run(int n) {
        ICalc c=new Counter();
        int[] xs=new int[n];
        int result=0;
        for(int i=0;i<n;i++){
            try {
                xs[i]=c.Next(i);
                result+=Get(xs,i)/(i%4);
            }
            catch(DivideByZeroException){result-=11;}
            finally {result^=i+9;}
        }
        return Sum(result,__arglist(((Counter)c).total,"three",13L))+Sum(7,__arglist())+new Record().RoundTrip(n);
    }
    public static void Main() {Console.WriteLine(Run(31));}
}"#,
    )
    .unwrap();
    assert!(
        Command::new("mcs")
            .current_dir(&root)
            .args(["-optimize+", "-unsafe", "Program.cs"])
            .status()
            .unwrap()
            .success()
    );
    let reference = Command::new("mono")
        .current_dir(&root)
        .arg("Program.exe")
        .output()
        .unwrap();
    assert!(reference.status.success());
    let reference = String::from_utf8(reference.stdout).unwrap();
    let run = |mode: &str| {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "native_frames_match_reference",
                "--ignored",
                "--nocapture",
            ])
            .env("HOME", &root)
            .env("CLR_BASELINE_TEST", mode)
            .env("CLR_REFERENCE", reference.trim())
            .env(
                "CRYSIRROR_CLR_LLVM_EAGER",
                if mode == "demand" { "0" } else { "1" },
            )
            .env(
                "CRYSIRROR_CLR_BASELINE",
                if mode.ends_with("off") { "0" } else { "1" },
            )
            .env(
                "CRYSIRROR_CLR_LLVM_CACHE",
                if mode.ends_with("off") || mode == "memory" {
                    PathBuf::from("0")
                } else {
                    root.join("cache")
                },
            )
            .env("CRYSIRROR_CLR_LLVM_REPORT", "1")
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{mode} {err}");
        if mode == "demand" {
            assert!(
                err.contains("failed_compilations=0") && err.contains("fallback_entries=0"),
                "{err}"
            );
            assert!(
                !err.contains("demand_compiles=0 ") && !err.contains("demand_entries=0 "),
                "{err}"
            );
        } else if !mode.ends_with("off") {
            eprintln!("{mode}: {err}");
            assert!(err.contains(" missing=0 ") && err.contains("fallback_entries=0"));
            assert!(!err.contains("executed_methods=0 "));
            assert_eq!(
                err.contains("cache_hit=true"),
                DISK && !matches!(mode, "cold" | "corrupt" | "memory")
            );
        }
        let out = String::from_utf8(output.stdout).unwrap();
        out.lines()
            .find(|line| line.starts_with("managed steps"))
            .unwrap()
            .to_owned()
    };
    let steps = run("off");
    for mode in ["demand", "memory", "cold", "warm", "stress"] {
        assert_eq!(run(mode), steps);
    }
    assert_eq!(run("limitoff"), run("limit"));
    if DISK {
        let cache = fs::read_dir(root.join("cache"))
            .unwrap()
            .flatten()
            .find(|e| e.file_name().to_string_lossy().starts_with("arm-"))
            .unwrap()
            .path();
        let mut bytes = fs::read(&cache).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&cache, &bytes).unwrap();
        assert_eq!(run("corrupt"), steps);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "requires UNITY_MODULES_2018, no game execution"]
fn original_managed_inventory() {
    if std::env::var_os("CLR_INVENTORY_CHILD").is_none() {
        let cache = std::env::temp_dir().join(format!(
            "crysirror-inventory-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut totals = None;
        for pass in ["cold", "warm"] {
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "original_managed_inventory",
                    "--ignored",
                    "--nocapture",
                ])
                .env("CLR_INVENTORY_CHILD", pass)
                .env("CRYSIRROR_CLR_LLVM_REPORT", "1")
                .env_remove("CRYSIRROR_CLR_LLVM_EAGER")
                .env("CRYSIRROR_CLR_BASELINE", "1")
                .env("CRYSIRROR_CLR_LLVM_CACHE", &cache)
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&output.stderr);
            eprintln!("{pass} {log}");
            assert!(output.status.success());
            let mut definitions = 0;
            let mut bodies = 0;
            let mut code = 0;
            let mut modules = 0;
            for line in log
                .lines()
                .filter(|s| s.starts_with("CLR baseline module="))
            {
                let field = |name: &str| {
                    line.split_ascii_whitespace()
                        .find_map(|s| s.strip_prefix(name))
                        .unwrap()
                        .parse::<usize>()
                        .unwrap()
                };
                modules += 1;
                assert_eq!(field("missing="), 0, "{line}");
                assert_eq!(field("compiled="), field("bodies="), "{line}");
                if field("bodies=") > 0 {
                    assert_eq!(
                        line.contains("cache_hit=true"),
                        DISK && pass == "warm",
                        "{line}"
                    );
                }
                definitions += field("methods=");
                bodies += field("bodies=");
                code += field("code=");
            }
            assert!(modules > 0 && bodies > 0);
            assert!(log.contains(&format!("CIL inventory {bodies}\n")));
            let result = (modules, definitions, bodies, code);
            eprintln!("{pass} modules, definitions, bodies, executable bytes = {result:?}");
            assert_eq!(*totals.get_or_insert(result), result);
        }
        if DISK {
            fs::remove_dir_all(cache).unwrap();
        }
        return;
    }
    let root = PathBuf::from(std::env::var_os("UNITY_MODULES_2018").unwrap());
    let mut paths: Vec<_> = fs::read_dir(root)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|s| s == "dll"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty());
    let mut vm = Runtime::with_game_config(Default::default());
    let mut total = 0;
    for path in paths {
        let id = vm
            .load_file(&path)
            .unwrap_or_else(|err| panic!("{path:?}: {err}"));
        let module = vm.assembly(id).unwrap();
        total += module.methods.iter().filter(|m| m.body.is_some()).count();
    }
    eprintln!("CIL inventory {total}");
    assert!(total > 0);
}

#[test]
#[ignore = "requires the original Mono mscorlib under UNITY_MODULES_2018"]
fn original_vararg_concat() {
    let root = PathBuf::from(std::env::var_os("UNITY_MODULES_2018").unwrap());
    let mut vm = Runtime::with_game_config(Default::default());
    let id = vm.load_file(root.join("mscorlib.dll")).unwrap();
    vm.select_core_library_types(id, &[]).unwrap();
    let image = vm.assembly(id).unwrap();
    let token = image
        .methods
        .iter()
        .find(|m| {
            m.name == "Concat"
                && m.signature.calling_convention == 5
                && image.type_name(m.owner).is_ok_and(|n| n == "System.String")
        })
        .unwrap()
        .token;
    let values = ["AB", "12", "CD", "34"].map(|s| Value::Object(vm.string(s).unwrap()));
    let answer = vm
        .invoke(unity_clr::MethodHandle::new(id, token), &values)
        .unwrap()
        .unwrap();
    assert_eq!(
        String::from_utf16(&vm.string_value(&answer).unwrap()).unwrap(),
        "AB12CD34"
    );
}
