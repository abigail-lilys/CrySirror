// SPDX-License-Identifier: MPL-2.0
//! Linked call sites, field positions, element and address instructions must
//! keep the semantics of the generic interpreter. The programs exercise each
//! kind of site with changing receivers, failures and storage types; Mono
//! with double-precision Single arithmetic is the reference.
use std::{fs, path::PathBuf, process::Command};

#[test]
#[ignore = "child process of the comparisons"]
fn game_domain_child() {
    let Some(program) = std::env::var_os("CRYSIRROR_TEST_PROGRAM") else { return };
    // Game domains start guest threads only under finite budgets.
    let mut config = unity_clr::runtime::RuntimeConfig::default();
    config.max_steps = Some(1 << 32);
    let mut vm = unity_clr::Runtime::with_game_config(config);
    let mut limits = vm.resource_limits().clone();
    limits.max_guest_threads = Some(64);
    vm.set_resource_limits(limits).unwrap();
    let assembly = vm.load_file(PathBuf::from(program)).unwrap();
    vm.invoke_static(assembly, &std::env::var("CRYSIRROR_TEST_ENTRY").unwrap(), "Main", &[]).unwrap();
    assert_eq!(vm.output(), std::env::var("CRYSIRROR_TEST_EXPECTED").unwrap());
}

/// Native compilers are chosen explicitly, never by default.
#[test]
fn interpreter_is_the_default() {
    if std::env::var_os("CRYSIRROR_CLR_LLVM_CACHE").is_none() {
        assert!(unity_clr::Runtime::with_game_config(Default::default()).llvm_stats().is_none());
    }
}

fn run(name: &str, entry: &str, source: &str) {
    run_compiled("mcs", name, entry, source);
}

fn run_compiled(compiler: &str, name: &str, entry: &str, source: &str) {
    let dir: PathBuf = std::env::temp_dir().join(format!("crysirror-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("Program.cs"), source).unwrap();
    let compiled = Command::new(compiler).current_dir(&dir).args(["-optimize+", "-unsafe", "Program.cs"]).output().unwrap();
    assert!(compiled.status.success(), "{}{}", String::from_utf8_lossy(&compiled.stdout), String::from_utf8_lossy(&compiled.stderr));
    let reference = Command::new("mono").current_dir(&dir).args(["-O=-float32", "Program.exe"]).output().unwrap();
    assert!(reference.status.success(), "{}", String::from_utf8_lossy(&reference.stderr));
    for stress in ["0", "1"] {
        let output = Command::new(env!("CARGO_BIN_EXE_crysirror-clr"))
            .current_dir(&dir)
            .args(["run", "Program.exe", "--no-probe"])
            .env("UNITY_CLR_GC_STRESS", stress)
            .output()
            .unwrap();
        assert!(output.status.success(), "stress {stress}: {}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&reference.stdout), "{name}, stress {stress}");
    }
    // Native compilation applies to game domains only.
    for native in ["0", "1"] {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "game_domain_child", "--ignored", "--nocapture"])
            .env("CRYSIRROR_TEST_PROGRAM", dir.join("Program.exe"))
            .env("CRYSIRROR_TEST_EXPECTED", String::from_utf8_lossy(&reference.stdout).as_ref())
            .env("CRYSIRROR_TEST_ENTRY", entry)
            .env("CRYSIRROR_CLR_BASELINE", native)
            .env("CRYSIRROR_CLR_LLVM_CACHE", "0")
            .env("CRYSIRROR_CLR_LLVM_REPORT", "1")
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{name}, native {native}: {log}");
        let supported = cfg!(all(
            any(target_arch = "aarch64", target_arch = "x86_64"),
            any(target_os = "macos", target_os = "windows", target_os = "linux")
        ));
        assert_eq!(log.contains("CLR baseline executed_methods="), native == "1" && supported, "{log}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "requires mcs and mono"]
fn linked_sites_match_mono() {
    run("inline-caches", "InlineCaches", include_str!("harness/InlineCaches.cs"));
}

#[test]
#[ignore = "requires mcs and mono"]
fn indirect_access_matches_mono() {
    run("indirect-access", "Extra", include_str!("harness/IndirectAccess.cs"));
}

/// A pointer to one struct read and written as another of the same shape.
#[test]
#[ignore = "requires mcs and mono"]
fn struct_pointers_viewed_as_another_struct() {
    run("struct-views", "Program", r#"
using System;
struct Pair { public int A; public float B; }
struct Mirror { public int X; public float Y; }
struct Wide { public long Whole; }
struct Outer { public int Head; public Pair Inner; }
unsafe static class Program {
    static float Read(Pair p) { return ((Mirror*)&p)->Y + ((Mirror*)&p)->X; }
    static void Main() {
        Pair p; p.A = 7; p.B = 1.5f;
        Console.WriteLine(Read(p) == 8.5f);
        ((Mirror*)&p)->X = 40;
        Console.WriteLine(p.A);
        Outer o = new Outer(); o.Inner.A = 3; o.Inner.B = 0.25f;
        Console.WriteLine(((Mirror*)&o.Inner)->X);
        ((Mirror*)&o.Inner)->Y = 2f;
        Console.WriteLine(o.Inner.B == 2f);
        Pair[] many = new Pair[3];
        for (int i = 0; i < 3; i++) fixed (Pair* at = &many[i]) { ((Mirror*)at)->X = i * 5; }
        Console.WriteLine(many[0].A + many[1].A + many[2].A);
        Pair bits; bits.A = 1; bits.B = 0f;
        Console.WriteLine(((Wide*)&bits)->Whole);
        long raw = 0x0000000200000009L;
        Console.WriteLine(((Mirror*)&raw)->X);
    }
}
"#);
}

/// Fixed buffers, also inside a struct that holds references.
#[test]
#[ignore = "requires csc and mono"]
fn fixed_buffers_in_structs_match_mono() {
    run_compiled("csc", "fixed-buffers", "Program", r#"
using System;
using System.Collections.Generic;
unsafe struct Plain {
    public int Head; public fixed int Ids[4]; public fixed bool Used[4]; public short Last;
    public void Fill(int k) { for (int i = 0; i < 4; i++) { Ids[i] = k * 10 + i; Used[i] = (i & 1) == 0; } }
    public int Sum() { int n = Head + Last; for (int i = 0; i < 4; i++) if (Used[i]) n += Ids[i]; return n; }
}
unsafe struct Batch {
    public int Start; public fixed int Ids[4]; public fixed bool Used[4]; public List<int> Lights; public string Name;
    public void Fill(int k) { for (int i = 0; i < 4; i++) { Used[i] = i != 2; Ids[i] = k + i; } }
    public int Sum() { int n = Start; for (int i = 0; i < 4; i++) if (Used[i]) n += Ids[i]; return n; }
    public int Pinned() { int n = 0; fixed (int* p = Ids) { p[3] = 1000; for (int* q = p; q < p + 4; q++) n += *q; } return n; }
}
unsafe class Holder { public Plain P; public Batch B; public static Batch Shared; }
unsafe static class Program {
    static void Main() {
        Plain p = new Plain(); p.Head = 1; p.Last = 2; p.Fill(3); Console.WriteLine(p.Sum());
        Plain copy = p; copy.Ids[0] = 500; Console.WriteLine(p.Sum() + " " + copy.Sum());
        Batch b = new Batch(); b.Start = 7; b.Name = "n"; b.Fill(20); Console.WriteLine(b.Sum() + b.Name);
        Batch other = b; other.Ids[1] = 90; Console.WriteLine(b.Sum() + " " + other.Sum());
        Console.WriteLine(b.Pinned() + " " + b.Sum());
        Batch[] many = new Batch[3];
        for (int i = 0; i < 3; i++) { many[i].Lights = new List<int> { i }; many[i].Fill(i * 100); }
        ref Batch second = ref many[1]; second.Ids[3] = 5;
        Console.WriteLine(many[0].Sum() + " " + many[1].Sum() + " " + many[2].Sum() + " " + many[2].Lights[0]);
        Holder h = new Holder(); h.P.Fill(4); h.B.Fill(6); fixed (int* q = h.B.Ids) q[0] = 60;
        Console.WriteLine(h.P.Sum() + " " + h.B.Sum() + " " + h.B.Pinned());
        Holder.Shared.Fill(8); Console.WriteLine(Holder.Shared.Sum());
        h.B = new Batch(); Console.WriteLine(h.B.Sum());
    }
}
"#);
}
