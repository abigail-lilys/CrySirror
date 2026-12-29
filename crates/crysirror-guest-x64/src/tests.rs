// SPDX-License-Identifier: MPL-2.0
use crate::*;
use std::sync::{Arc, Mutex};

struct NoFiles;
impl Files for NoFiles {
    fn read(&self, path: &str) -> Option<Arc<Vec<u8>>> {
        (path == "a/b.txt").then(|| Arc::new(b"text".to_vec()))
    }
    fn stat(&self, _: &str) -> Option<Stat> {
        None
    }
}

fn machine(jit: bool, code: &[u8]) -> (Machine, u64) {
    let mut m = Machine::new(Box::new(NoFiles), jit).unwrap();
    let at = 0x1_8000_0000;
    m.map(at, 0x1000).unwrap();
    m.write(at, code).unwrap();
    m.executable(at, 0x1000).unwrap();
    m.start().unwrap();
    (m, at)
}

#[test]
fn guest_code_returns_the_same_result_with_and_without_the_jit() {
    // xor eax,eax; L: add rax,rcx; dec rcx; jnz L; ret
    let code = [
        0x31, 0xc0, 0x48, 0x01, 0xc8, 0x48, 0xff, 0xc9, 0x75, 0xf8, 0xc3,
    ];
    for jit in [false, true] {
        let (mut m, at) = machine(jit, &code);
        assert_eq!(m.call(at, &[100_000]).unwrap(), 5_000_050_000);
    }
}

#[test]
fn repeated_x64_instructions_preserve_memory_flags_and_relative_targets() {
    let body = [
        0x48, 0x8b, 0x05, 0x19, 0, 0, 0, // mov rax,[rip+25]
        0x48, 0x01, 0xc8, // add rax,rcx
        0x48, 0x83, 0x12, 0x00, // adc qword ptr [rdx],0
        0x48, 0x01, 0xc8, // add rax,rcx
        0x48, 0x83, 0x12, 0x00, // adc qword ptr [rdx],0
        0xc3,
    ];
    let mut code = vec![0; 128];
    for (base, value) in [(0, u64::MAX), (64, 14)] {
        code[base..base + body.len()].copy_from_slice(&body);
        code[base + 32..base + 40].copy_from_slice(&value.to_le_bytes());
    }
    // Hit the same instruction shapes at two PCs. The first add carries
    // only at the first PC. Both the IR and observable results must match.
    let mut reference = Vec::new();
    for jit in [false, true] {
        let (mut m, at) = machine(jit, &code);
        let p = m.alloc(8).unwrap();
        m.w64(p, 0).unwrap();
        for (i, (entry, expected)) in [(at, 1), (at + 64, 16)].into_iter().enumerate() {
            let group = m.vm.lift(entry).unwrap();
            let ir = group
                .to_string(&m.vm.code.blocks, &m.vm.cpu.arch.sleigh, false)
                .unwrap();
            if jit {
                assert_eq!(ir, reference[i]);
            } else {
                reference.push(ir);
            }
            assert_eq!(m.call(entry, &[1, p]).unwrap(), expected);
            assert_eq!(m.r64(p).unwrap(), 1);
        }
    }
}

#[test]
fn provided_imports_receive_arguments_and_may_call_back() {
    // sub rsp,0x28; call [rip+7]; add rsp,0x28; ret
    let mut code = vec![
        0x48, 0x83, 0xec, 0x28, 0xff, 0x15, 0x06, 0, 0, 0, 0x48, 0x83, 0xc4, 0x28, 0xc3, 0xcc,
    ];
    code.extend([0; 8]);
    code.extend([0x48, 0x8d, 0x04, 0x11, 0xc3]); // lea rax,[rcx+rdx]; ret
    let (mut m, at) = machine(false, &code);
    let seen = Arc::new(Mutex::new(vec![]));
    let log = seen.clone();
    let stub = m.provide(
        "Test::Import",
        Arc::new(move |m| {
            let args = [m.arg(0)?, m.arg(1)?, m.arg(2)?, m.arg(3)?, m.arg(4)?];
            log.lock().unwrap().push(args);
            Ok(Out::Ret(m.call(at + 24, &[args[0], args[1]])? * 2))
        }),
    );
    m.w64(at + 16, stub).unwrap();
    // The guest's own stack slot, not the outer caller's, holds argument 4.
    assert_eq!(m.call(at, &[3, 4, 5, 6]).unwrap(), 14);
    assert_eq!(seen.lock().unwrap()[0][..4], [3, 4, 5, 6]);
}

#[test]
fn unknown_imports_stop_with_their_name() {
    let (mut m, _) = machine(false, &[0xc3]);
    let stub = m.stub("NoSuchFunction");
    let error = m.call(stub, &[]).unwrap_err().to_string();
    assert!(
        error.contains("NoSuchFunction") && error.contains("not implemented"),
        "{error}"
    );
}

#[test]
fn waiting_threads_let_the_signalling_thread_run() {
    // Worker: sub rsp,0x28; call [rip+..]=SetEvent; add rsp,0x28; ret
    let mut code = vec![
        0x48, 0x83, 0xec, 0x28, 0xff, 0x15, 0x06, 0, 0, 0, 0x48, 0x83, 0xc4, 0x28, 0xc3, 0xcc,
    ];
    code.extend([0; 8]);
    let (mut m, at) = machine(false, &code);
    let set = m.stub("SetEvent");
    m.w64(at + 16, set).unwrap();
    let event = m.handle(Object::Event {
        manual: false,
        set: false,
    });
    m.spawn(at, event, 1 << 20, false).unwrap();
    let wait = m.stub("WaitForSingleObjectEx");
    assert_eq!(m.call(wait, &[event, 0xffff_ffff]).unwrap(), 0);
    assert_eq!(m.call(wait, &[event, 0]).unwrap(), 0x102);
}

#[test]
fn files_stay_inside_the_game_directory() {
    let (mut m, _) = machine(false, &[0xc3]);
    let open = m.stub("CreateFileW");
    for (path, found) in [
        ("C:\\game\\a\\b.txt", true),
        ("a/x/../b.txt", true),
        ("..\\a\\b.txt", false),
        ("C:\\Windows\\a\\b.txt", false),
    ] {
        let p = m.new_wstr(path).unwrap();
        let handle = m.call(open, &[p, 0x8000_0000, 0, 0, 3, 0, 0]).unwrap();
        assert_eq!(handle != u64::MAX, found, "{path}");
        if found {
            // The two spellings resolve to the same file opened exclusively.
            let again = m.call(open, &[p, 0x8000_0000, 0, 0, 3, 0, 0]).unwrap();
            assert_eq!(again, u64::MAX);
            let last = m.stub("GetLastError");
            assert_eq!(m.call(last, &[]).unwrap(), 32);
            let close = m.stub("CloseHandle");
            assert_eq!(m.call(close, &[handle]).unwrap(), 1);
        }
    }
}

#[test]
fn stub_table_supports_more_than_4096_imports() {
    let (mut m, _) = machine(true, &[0xc3]);
    for i in 0..5000 {
        m.stub(&format!("Dummy::Import{i}"));
    }
    let last = m.provide("Dummy::Last", Arc::new(|m| Ok(Out::Ret(m.arg(0)? + 7))));
    assert_eq!(m.call(last, &[35]).unwrap(), 42);
}

#[test]
fn truncated_images_are_errors() {
    let (mut m, _) = machine(false, &[0xc3]);
    assert!(m.load(b"MZ", "short.dll").is_err());
    let mut image = vec![0; 0x80];
    image[0x3c] = 0x70;
    assert!(m.load(&image, "short.dll").is_err());
}

#[test]
fn float_arguments_and_returns_work_with_and_without_jit() {
    // Guest function (rcx = ptr to [f32, f32, f64], rdx = ptr to output f64):
    //   sub rsp, 0x28
    //   mov rbx, rdx
    //   movss xmm0, [rcx]
    //   movss xmm1, [rcx+4]
    //   movsd xmm2, [rcx+8]
    //   call [rip + offset_to_import_slot]
    //   movsd [rbx], xmm0
    //   add rsp, 0x28
    //   ret
    let mut code = vec![
        0x53, // push rbx
        0x48, 0x83, 0xec, 0x20, // sub rsp, 0x20
        0x48, 0x89, 0xd3, // mov rbx, rdx
        0xf3, 0x0f, 0x10, 0x01, // movss xmm0, [rcx]
        0xf3, 0x0f, 0x10, 0x49, 0x04, // movss xmm1, [rcx+4]
        0xf2, 0x0f, 0x10, 0x51, 0x08, // movsd xmm2, [rcx+8]
        0xff, 0x15, 0x0a, 0x00, 0x00, 0x00, // call [rip+10] -> at + 38
        0xf2, 0x0f, 0x11, 0x03, // movsd [rbx], xmm0
        0x48, 0x83, 0xc4, 0x20, // add rsp, 0x20
        0x5b, // pop rbx
        0xc3, // ret
    ];
    assert_eq!(code.len(), 38);
    code.extend([0u8; 8]); // import pointer at + 38

    for jit in [false, true] {
        let (mut m, at) = machine(jit, &code);
        let stub = m.provide(
            "Test::FloatMix",
            Arc::new(|m| {
                let a = f32::from_bits(m.float_arg(0)? as u32);
                let b = f32::from_bits(m.float_arg(1)? as u32);
                let c = f64::from_bits(m.float_arg(2)?);
                let sum = f64::from(a + b) * c;
                m.return_float(sum.to_bits());
                Ok(Out::Ret(0))
            }),
        );
        m.w64(at + 38, stub).unwrap();
        let input = m.alloc(16).unwrap();
        let output = m.alloc(8).unwrap();
        m.write(input, &1.5f32.to_le_bytes()).unwrap();
        m.write(input + 4, &2.25f32.to_le_bytes()).unwrap();
        m.write(input + 8, &4.0f64.to_le_bytes()).unwrap();
        m.call(at, &[input, output]).unwrap();
        let got = f64::from_bits(m.r64(output).unwrap());
        assert_eq!(got, 15.0, "jit={jit}");
    }
}

#[test]
fn stepped_reentrant_intercepted_imports_work_in_jit() {
    // Function A (at + 0): sub rsp, 0x28; call [rip+6]; add rsp, 0x28; ret (slot at +16)
    // Function B (at + 24): lea rax, [rcx + 100]; ret
    let mut code = vec![
        0x48, 0x83, 0xec, 0x28, 0xff, 0x15, 0x06, 0, 0, 0, 0x48, 0x83, 0xc4, 0x28, 0xc3, 0xcc,
    ];
    code.extend([0u8; 8]); // slot at +16
    code.extend([0x48, 0x8d, 0x41, 0x64, 0xc3]); // lea rax, [rcx+100]; ret at +24

    for jit in [false, true] {
        let (mut m, at) = machine(jit, &code);
        let stub = m.intercept("Test::Reentrant");
        m.w64(at + 16, stub).unwrap();

        m.set(1, 0xca11);
        m.return_float(0x5a5a);
        let mut frame = m.begin_call(at, &[7]).unwrap();
        let pause = m.resume_call(&mut frame).unwrap();
        assert_eq!(pause, Pause::Import("Test::Reentrant".into()));
        let arg0 = m.arg(0).unwrap();
        assert_eq!(arg0, 7);
        // Reentrantly call guest Function B while outer frame is paused!
        m.return_float(0xca11ba);
        let inner = m.call(at + 24, &[arg0 * 2]).unwrap();
        assert_eq!(inner, 114);
        assert_eq!(m.arg(0).unwrap(), 7);
        assert_eq!(m.float_arg(0).unwrap(), 0xca11ba);
        m.complete_import(&mut frame, Ok(Out::Ret(inner + 1)))
            .unwrap();
        let done = m.resume_call(&mut frame).unwrap();
        assert_eq!(done, Pause::Returned(115));
        m.end_call(frame);
        assert_eq!(m.reg(1), 0xca11);
        assert_eq!(m.float_arg(0).unwrap(), 0x5a5a);
        assert!(std::mem::size_of::<CallFrame>() < 256);
    }
}

#[test]
fn crypt_gen_random_and_wait_on_address_work() {
    let (mut m, _) = machine(false, &[0xc3]);
    let buf = m.alloc(32).unwrap();
    let gen_rand = m.stub("CryptGenRandom");
    assert_eq!(m.call(gen_rand, &[0x55, 32, buf]).unwrap(), 1);
    let bytes = m.read(buf, 32).unwrap();
    assert!(
        bytes.iter().any(|&b| b != 0),
        "expected non-zero random bytes"
    );

    // Worker thread: writes 1 to [rcx] then calls WakeByAddressAll(rcx).
    //   sub rsp, 0x28
    //   mov dword ptr [rcx], 1
    //   call [rip+6] -> slot at +17
    //   add rsp, 0x28
    //   ret
    let mut worker = vec![
        0x48, 0x83, 0xec, 0x28, // sub rsp, 0x28 (4)
        0xc7, 0x01, 0x01, 0x00, 0x00, 0x00, // mov dword ptr [rcx], 1 (6 -> 10)
        0xff, 0x15, 0x06, 0x00, 0x00, 0x00, // call [rip+6] (6 -> 16, target at 22)
        0x48, 0x83, 0xc4, 0x28, // add rsp, 0x28 (4 -> 20)
        0xc3, 0xcc, // ret, int3 (2 -> 22)
    ];
    worker.extend([0u8; 8]); // slot at +22
    let (mut m, at) = machine(true, &worker);
    let wake = m.stub("WakeByAddressAll");
    m.w64(at + 22, wake).unwrap();
    let flag = m.alloc(8).unwrap();
    let undesired = m.alloc(8).unwrap();
    m.w32(flag, 0).unwrap();
    m.w32(undesired, 0).unwrap();
    m.spawn(at, flag, 1 << 20, false).unwrap();
    let wait_addr = m.stub("WaitOnAddress");
    assert_eq!(
        m.call(wait_addr, &[flag, undesired, 4, 0xffff_ffff])
            .unwrap(),
        1
    );
    assert_eq!(m.r32(flag).unwrap(), 1);
}

#[test]
fn synthetic_pe64_il2cpp_exports_boot_and_run_in_jit() {
    // Build a minimal valid PE64 DLL whose exports redirect to host-provided
    // mock IL2CPP C-API stubs, plus one real x86-64 "managed method" that
    // invokes an internal call registered via `il2cpp_add_internal_call`.
    let pe = build_mock_pe64(&[
        "il2cpp_set_data_dir",
        "il2cpp_init",
        "il2cpp_domain_get",
        "il2cpp_domain_get_assemblies",
        "il2cpp_assembly_get_image",
        "il2cpp_image_get_name",
        "il2cpp_image_get_class_count",
        "il2cpp_image_get_class",
        "il2cpp_class_from_name",
        "il2cpp_class_get_name",
        "il2cpp_class_get_namespace",
        "il2cpp_class_get_method_from_name",
        "il2cpp_add_internal_call",
        "il2cpp_resolve_icall",
        "il2cpp_runtime_invoke",
    ]);

    for jit in [false, true] {
        let mut m = Machine::new(Box::new(NoFiles), jit).unwrap();
        let base = m.load(&pe, "MockGameAssembly.dll").unwrap();
        assert_eq!(base, 0x1_8000_0000);

        // Allocate fake IL2CPP metadata pointers in guest memory.
        let asm_list = m.alloc(8).unwrap();
        let asm_ptr = m.alloc(8).unwrap();
        let img_ptr = m.alloc(8).unwrap();
        let cls_ptr = m.alloc(8).unwrap();
        let img_name = m.new_cstr("Assembly-CSharp.dll").unwrap();
        let cls_ns = m.new_cstr("Game").unwrap();
        let cls_name = m.new_cstr("Boot").unwrap();
        let icall_slot = m.alloc(8).unwrap();
        m.w64(asm_list, asm_ptr).unwrap();

        // Real x86-64 guest "managed method": calls [icall_slot](41) and adds 1.
        let code_at = m.region(0x1000).unwrap();
        let mut method_code = vec![
            0x48, 0x83, 0xec, 0x28, // sub rsp, 0x28
            0x48, 0xc7, 0xc1, 41, 0, 0, 0, // mov rcx, 41
            0x48, 0xb8, // mov rax, imm64 (icall_slot)
        ];
        method_code.extend(icall_slot.to_le_bytes());
        method_code.extend([
            0xff, 0x10, // call [rax]
            0x48, 0x83, 0xc0, 0x01, // add rax, 1
            0x48, 0x83, 0xc4, 0x28, // add rsp, 0x28
            0xc3, // ret
        ]);
        m.write(code_at, &method_code).unwrap();
        m.executable(code_at, 0x1000).unwrap();

        // Bind mock IL2CPP runtime exports as provided imports.
        m.provide("il2cpp_set_data_dir", Arc::new(|_| Ok(Out::Ret(0))));
        m.provide("il2cpp_init", Arc::new(|_| Ok(Out::Ret(1))));
        m.provide("il2cpp_domain_get", Arc::new(|_| Ok(Out::Ret(0x1000))));
        m.provide(
            "il2cpp_domain_get_assemblies",
            Arc::new(move |m| {
                let count_out = m.arg(1)?;
                m.w64(count_out, 1)?;
                Ok(Out::Ret(asm_list))
            }),
        );
        m.provide(
            "il2cpp_assembly_get_image",
            Arc::new(move |_| Ok(Out::Ret(img_ptr))),
        );
        m.provide(
            "il2cpp_image_get_name",
            Arc::new(move |_| Ok(Out::Ret(img_name))),
        );
        m.provide(
            "il2cpp_image_get_class_count",
            Arc::new(|_| Ok(Out::Ret(1))),
        );
        m.provide(
            "il2cpp_image_get_class",
            Arc::new(move |_| Ok(Out::Ret(cls_ptr))),
        );
        m.provide(
            "il2cpp_class_from_name",
            Arc::new(move |_| Ok(Out::Ret(cls_ptr))),
        );
        m.provide(
            "il2cpp_class_get_name",
            Arc::new(move |_| Ok(Out::Ret(cls_name))),
        );
        m.provide(
            "il2cpp_class_get_namespace",
            Arc::new(move |_| Ok(Out::Ret(cls_ns))),
        );
        m.provide(
            "il2cpp_class_get_method_from_name",
            Arc::new(move |_| Ok(Out::Ret(code_at))),
        );
        m.provide(
            "il2cpp_add_internal_call",
            Arc::new(move |m| {
                let fn_ptr = m.arg(1)?;
                m.w64(icall_slot, fn_ptr)?;
                Ok(Out::Ret(0))
            }),
        );
        m.provide(
            "il2cpp_resolve_icall",
            Arc::new(move |m| Ok(Out::Ret(m.r64(icall_slot)?))),
        );
        m.provide(
            "il2cpp_runtime_invoke",
            Arc::new(move |m| {
                let method = m.arg(0)?;
                let thrown = m.arg(3)?;
                m.w64(thrown, 0)?;
                let val = m.call(method, &[])?;
                Ok(Out::Ret(val))
            }),
        );

        let rt = crate::il2cpp::Il2Cpp::start(&mut m, "Test_Data").unwrap();
        assert_eq!(rt.images().len(), 1);
        assert_eq!(rt.images()[0].0, "Assembly-CSharp.dll");
        assert_eq!(rt.image_classes(&mut m, img_ptr).unwrap(), vec![cls_ptr]);
        assert_eq!(rt.class_name(&mut m, cls_ptr).unwrap(), "Boot");
        assert_eq!(rt.class_namespace(&mut m, cls_ptr).unwrap(), "Game");

        rt.provide(
            &mut m,
            "UnityEngine.Test::Double(System.Int32)",
            Arc::new(|m| Ok(Out::Ret(m.arg(0)? * 2))),
        )
        .unwrap();
        assert_ne!(
            rt.resolve_icall(&mut m, "UnityEngine.Test::Double(System.Int32)")
                .unwrap(),
            0
        );
        let method = rt
            .method(&mut m, "Assembly-CSharp", "Game", "Boot", "Init", 0)
            .unwrap()
            .unwrap();
        assert_eq!(
            rt.invoke(&mut m, method, 0, &[]).unwrap(),
            crate::il2cpp::Outcome::Returned(83)
        );
    }
}

/// Builds a minimal valid PE64 DLL at base `0x1_8000_0000` with a no-op
/// `DllMain` (`mov eax, 1; ret`) and an export table where each exported name
/// jumps through the IAT to an imported stub of the same name.
fn build_mock_pe64(exports: &[&str]) -> Vec<u8> {
    let mut img = vec![0u8; 0x6000];
    let w16 = |b: &mut [u8], o: usize, v: u16| b[o..o + 2].copy_from_slice(&v.to_le_bytes());
    let w32 = |b: &mut [u8], o: usize, v: u32| b[o..o + 4].copy_from_slice(&v.to_le_bytes());
    let w64 = |b: &mut [u8], o: usize, v: u64| b[o..o + 8].copy_from_slice(&v.to_le_bytes());

    // DOS header
    img[0..2].copy_from_slice(b"MZ");
    w32(&mut img, 0x3c, 0x80);
    // PE header at 0x80
    img[0x80..0x84].copy_from_slice(b"PE\0\0");
    w16(&mut img, 0x84, 0x8664); // AMD64
    w16(&mut img, 0x86, 2); // 2 sections: .text (RVA 0x1000) and .rdata (RVA 0x2000)
    w16(&mut img, 0x94, 0xf0); // SizeOfOptionalHeader
    // Optional header at 0x98
    w16(&mut img, 0x98, 0x20b); // PE32+
    w32(&mut img, 0x98 + 16, 0x1000); // AddressOfEntryPoint -> DllMain
    w64(&mut img, 0x98 + 24, 0x1_8000_0000); // ImageBase
    w32(&mut img, 0x98 + 56, 0x6000); // SizeOfImage
    w32(&mut img, 0x98 + 60, 0x400); // SizeOfHeaders
    // Export dir (index 0) at RVA 0x2000, size 0x1000
    w32(&mut img, 0x98 + 112, 0x2000);
    w32(&mut img, 0x98 + 116, 0x1000);
    // Import dir (index 1) at RVA 0x3000, size 0x1000
    w32(&mut img, 0x98 + 120, 0x3000);
    w32(&mut img, 0x98 + 124, 0x1000);

    // Section headers at 0x98 + 0xf0 = 0x188
    let sec0 = 0x188;
    img[sec0..sec0 + 5].copy_from_slice(b".text");
    w32(&mut img, sec0 + 8, 0x1000);
    w32(&mut img, sec0 + 12, 0x1000);
    w32(&mut img, sec0 + 16, 0x1000);
    w32(&mut img, sec0 + 20, 0x1000);
    w32(&mut img, sec0 + 36, 0x6000_0020); // RX code

    let sec1 = sec0 + 40;
    img[sec1..sec1 + 6].copy_from_slice(b".rdata");
    w32(&mut img, sec1 + 8, 0x4000);
    w32(&mut img, sec1 + 12, 0x2000);
    w32(&mut img, sec1 + 16, 0x4000);
    w32(&mut img, sec1 + 20, 0x2000);
    w32(&mut img, sec1 + 36, 0xc000_0040); // RW data (so IAT is writable)

    // DllMain at RVA 0x1000: mov eax, 1; ret
    img[0x1000..0x1006].copy_from_slice(&[0xb8, 1, 0, 0, 0, 0xc3]);

    // Import directory at 0x3000: 1 descriptor for "mock.dll"
    let dll_name_rva = 0x3040u32;
    img[0x3040..0x3049].copy_from_slice(b"mock.dll\0");
    let ilt_rva = 0x3100u32;
    let iat_rva = 0x3800u32;
    w32(&mut img, 0x3000, ilt_rva);
    w32(&mut img, 0x3000 + 12, dll_name_rva);
    w32(&mut img, 0x3000 + 16, iat_rva);

    // Export directory at 0x2000
    let mut sorted: Vec<&str> = exports.to_vec();
    sorted.sort_unstable();
    let count = sorted.len() as u32;
    let funcs_rva = 0x2040u32;
    let names_rva = 0x2200u32;
    let ords_rva = 0x2400u32;
    let mut str_cursor = 0x4000usize;

    w32(&mut img, 0x2000 + 20, count);
    w32(&mut img, 0x2000 + 24, count);
    w32(&mut img, 0x2000 + 28, funcs_rva);
    w32(&mut img, 0x2000 + 32, names_rva);
    w32(&mut img, 0x2000 + 36, ords_rva);

    for (i, name) in sorted.iter().enumerate() {
        // Thunk in .text: jmp qword ptr [rip + disp] to IAT[i]
        let thunk_rva = 0x1010 + (i as u32) * 8;
        let iat_slot_rva = iat_rva + (i as u32) * 8;
        let disp = (iat_slot_rva as i32) - (thunk_rva as i32 + 6);
        let t = thunk_rva as usize;
        img[t] = 0xff;
        img[t + 1] = 0x25;
        img[t + 2..t + 6].copy_from_slice(&disp.to_le_bytes());

        // Hint/Name entry at str_cursor
        let hint_name_rva = str_cursor as u32;
        w16(&mut img, str_cursor, 0);
        str_cursor += 2;
        let name_rva = str_cursor as u32;
        img[str_cursor..str_cursor + name.len()].copy_from_slice(name.as_bytes());
        str_cursor += name.len() + 1;
        str_cursor = (str_cursor + 1) & !1;

        w64(&mut img, ilt_rva as usize + i * 8, u64::from(hint_name_rva));
        w64(&mut img, iat_rva as usize + i * 8, u64::from(hint_name_rva));

        w32(&mut img, funcs_rva as usize + i * 4, thunk_rva);
        w32(&mut img, names_rva as usize + i * 4, name_rva);
        w16(&mut img, ords_rva as usize + i * 2, i as u16);
    }
    img
}

#[test]
fn calendar_conversion_obeys_guest_values_and_rejects_invalid_dates() {
    for jit in [false, true] {
        let (mut m, _) = machine(jit, &[0xc3]);
        let st = m.alloc(16).unwrap();
        let ft = m.alloc(8).unwrap();
        let encode = m.stub("SystemTimeToFileTime");
        let decode = m.stub("FileTimeToSystemTime");
        let last_error = m.stub("GetLastError");
        for (mut fields, ticks, weekday) in [
            ([1601u16, 1, 99, 1, 0, 0, 0, 0], 0, 1),
            ([1970, 1, 99, 1, 0, 0, 0, 0], 116_444_736_000_000_000u64, 4),
            (
                [2000, 2, 99, 29, 23, 59, 59, 987],
                125_963_423_999_870_000,
                2,
            ),
        ] {
            let pack = |words: [u16; 8]| {
                words
                    .into_iter()
                    .flat_map(u16::to_le_bytes)
                    .collect::<Vec<_>>()
            };
            m.write(st, &pack(fields)).unwrap();
            assert_eq!(m.call(encode, &[st, ft]).unwrap(), 1);
            assert_eq!(m.r64(ft).unwrap(), ticks);
            m.w64(ft, ticks + 9999).unwrap();
            assert_eq!(m.call(decode, &[ft, st]).unwrap(), 1);
            fields[2] = weekday;
            assert_eq!(m.read(st, 16).unwrap(), pack(fields));
        }
        for fields in [
            [1900u16, 2, 0, 29, 0, 0, 0, 0],
            [1600, 1, 0, 1, 0, 0, 0, 0],
            [30828, 1, 0, 1, 0, 0, 0, 0],
            [2000, 1, 0, 1, 24, 0, 0, 0],
            [2000, 1, 0, 1, 0, 0, 59, 1000],
        ] {
            m.write(
                st,
                &fields
                    .into_iter()
                    .flat_map(u16::to_le_bytes)
                    .collect::<Vec<_>>(),
            )
            .unwrap();
            m.w64(ft, 1234).unwrap();
            assert_eq!(m.call(encode, &[st, ft]).unwrap(), 0);
            assert_eq!(m.call(last_error, &[]).unwrap(), 87);
            assert_eq!(m.r64(ft).unwrap(), 1234);
        }
        m.w64(ft, 1 << 63).unwrap();
        assert_eq!(m.call(decode, &[ft, st]).unwrap(), 0);
    }
}

#[test]
fn guest_random_fill_respects_buffer_boundaries() {
    let (mut m, _) = machine(true, &[0xc3]);
    let ptr = m.alloc(4101).unwrap();
    m.write(ptr, &[0xa5; 4101]).unwrap();
    let fill = m.stub("CryptGenRandom");
    assert_eq!(m.call(fill, &[0x55, 0, ptr]).unwrap(), 1);
    assert_eq!(m.read(ptr, 4101).unwrap(), vec![0xa5; 4101]);
    assert_eq!(m.call(fill, &[0x55, 4099, ptr + 1]).unwrap(), 1);
    let result = m.read(ptr, 4101).unwrap();
    assert_eq!([result[0], result[4100]], [0xa5; 2]);
    assert!(result[1..4100].iter().any(|&b| b != 0xa5));
}

#[test]
fn reciprocal_and_compare_preserve_independent_sse_lanes() {
    // movups xmm0,[rcx]; rcpps xmm1,xmm0; movups [rdx],xmm1
    // rcpss xmm1,[rcx]; movups [rdx+16],xmm1; cmpunordps xmm1,xmm0; movups [rdx+32],xmm1
    let code = [
        0x0f, 0x10, 0x01, 0x0f, 0x53, 0xc8, 0x0f, 0x11, 0x0a, 0xf3, 0x0f, 0x53, 0x09, 0x0f, 0x11,
        0x4a, 16, 0x0f, 0xc2, 0xc8, 3, 0x0f, 0x11, 0x4a, 32, 0xc3,
    ];
    for jit in [false, true] {
        let (mut m, at) = machine(jit, &code);
        let p = at + 0x2000;
        m.map(p, 4096).unwrap();
        let src = [2.0f32, -0.0, f32::from_bits(1), f32::from_bits(0x7f800123)];
        m.write(
            p,
            &src.into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>(),
        )
        .unwrap();
        m.call(at, &[p, p + 64]).unwrap();
        let bytes = m.read(p + 64, 48).unwrap();
        let lanes = bytes
            .chunks_exact(4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(
            &lanes[0..4],
            &[0.5f32.to_bits(), 0xff800000, 0x7f800000, 0x7fc00123]
        );
        assert_eq!(&lanes[4..8], &lanes[0..4]);
        assert_eq!(&lanes[8..12], &[0, 0, 0, u32::MAX]);
    }
}

#[test]
fn packed_divisions_use_the_correct_lane_width_and_operand_order() {
    // movups xmm0,[rcx]; divps xmm0,[rdx]; movups [rcx],xmm0
    // movups xmm1,[rcx+16]; movups xmm2,[rdx+16]; divpd xmm1,xmm2; movups [rcx+16],xmm1
    let code = [
        0x0f, 0x10, 0x01, 0x0f, 0x5e, 0x02, 0x0f, 0x11, 0x01, 0x0f, 0x10, 0x49, 16, 0x0f, 0x10,
        0x52, 16, 0x66, 0x0f, 0x5e, 0xca, 0x0f, 0x11, 0x49, 16, 0xc3,
    ];
    let pack = |a: [f32; 4], b: [f64; 2]| {
        a.into_iter()
            .flat_map(f32::to_le_bytes)
            .chain(b.into_iter().flat_map(f64::to_le_bytes))
            .collect::<Vec<_>>()
    };
    for jit in [false, true] {
        let (mut m, at) = machine(jit, &code);
        let p = at + 0x2000;
        m.map(p, 4096).unwrap();
        m.write(p, &pack([1., -2., 6., 0.], [8., 9.])).unwrap();
        m.write(p + 32, &pack([0., 2., -2., -1.], [4., -3.]))
            .unwrap();
        m.call(at, &[p, p + 32]).unwrap();
        assert_eq!(
            m.read(p, 32).unwrap(),
            pack([f32::INFINITY, -1., -3., -0.], [2., -3.])
        );
    }
}

#[test]
fn packed_min_max_and_sign_mask_preserve_operand_bits() {
    // movups xmm0,[rcx]; movups xmm1,xmm0; minps xmm0,[rdx]; maxps xmm1,[rdx]
    // movmskps eax,xmm0; movups [rcx],xmm0; movups [rcx+16],xmm1
    let code = [
        0x0f, 0x10, 0x01, 0x0f, 0x10, 0xc8, 0x0f, 0x5d, 0x02, 0x0f, 0x5f, 0x0a, 0x0f, 0x50, 0xc0,
        0x0f, 0x11, 0x01, 0x0f, 0x11, 0x49, 16, 0xc3,
    ];
    let pack = |v: [f32; 4]| v.into_iter().flat_map(f32::to_le_bytes).collect::<Vec<_>>();
    for jit in [false, true] {
        let (mut m, at) = machine(jit, &code);
        let p = at + 0x2000;
        m.map(p, 4096).unwrap();
        let nan = f32::from_bits(0x7fc000a1);
        m.write(p, &pack([0., nan, 1., -5.])).unwrap();
        m.write(p + 32, &pack([-0., 4., nan, 2.])).unwrap();
        assert_eq!(m.call(at, &[p, p + 32]).unwrap(), 9);
        assert_eq!(m.read(p, 16).unwrap(), pack([-0., 4., nan, -5.]));
        assert_eq!(m.read(p + 16, 16).unwrap(), pack([-0., 4., nan, 2.]));
    }
}

#[test]
fn long_paths_respect_the_guest_mount_and_buffer_sizes() {
    struct Mounted;
    impl Files for Mounted {
        fn read(&self, _: &str) -> Option<Arc<Vec<u8>>> {
            None
        }
        fn stat(&self, path: &str) -> Option<Stat> {
            match path {
                "data" => Some(Stat::Directory),
                "data/日本🌸.txt" | "file.txt" => Some(Stat::File(17)),
                _ => None,
            }
        }
    }
    for jit in [false, true] {
        let mut m = Machine::new(Box::new(Mounted), jit).unwrap();
        m.start().unwrap();
        let wide = m.stub("GetLongPathNameW");
        let ansi = m.stub("GetLongPathNameA");
        let last = m.stub("GetLastError");
        let path = r"C:\game\data\日本🌸.txt";
        let n = path.encode_utf16().count() as u64;
        let input = m.new_wstr(path).unwrap();
        assert_eq!(m.call(wide, &[input, 0, 0]).unwrap(), n + 1);
        let buf = m.new_wstr("unchanged").unwrap();
        assert_eq!(m.call(wide, &[input, buf, 1]).unwrap(), n + 1);
        assert_eq!(m.wstr(buf).unwrap(), "unchanged");
        assert_eq!(m.call(wide, &[input, input, n + 1]).unwrap(), n);
        assert_eq!(m.wstr(input).unwrap(), path);
        let a = m.new_cstr("file.txt").unwrap();
        assert_eq!(m.call(ansi, &[a, a, 9]).unwrap(), 8);
        for (path, error) in [
            (r"C:\game\data\absent", 2),
            (r"C:\game\missing\file", 3),
            (r"C:\game\..\file.txt", 3),
            (r"C:\gamefile.txt", 3),
            (r"C:\game\D:\file.txt", 3),
        ] {
            let p = m.new_wstr(path).unwrap();
            assert_eq!(m.call(wide, &[p, buf, 1]).unwrap(), 0);
            assert_eq!(m.call(last, &[]).unwrap(), error);
            assert_eq!(m.wstr(buf).unwrap(), "unchanged");
        }
    }
}

#[test]
fn baselib_dynamic_imports_share_win32_modules_and_preserve_first_error() {
    for jit in [false, true] {
        let mut m = Machine::new(Box::new(NoFiles), jit).unwrap();
        m.start().unwrap();
        let open = m.stub("?Baselib_DynamicLibrary_OpenUtf16@il2cpp_baselib@@YA?AUBaselib_DynamicLibrary_Handle@1@PEBGPEAUBaselib_ErrorState@1@@Z");
        let get = m.stub("?Baselib_DynamicLibrary_GetFunction@il2cpp_baselib@@YAPEAXUBaselib_DynamicLibrary_Handle@1@PEBDPEAUBaselib_ErrorState@1@@Z");
        let close = m.stub(
            "?Baselib_DynamicLibrary_Close@il2cpp_baselib@@YAXUBaselib_DynamicLibrary_Handle@1@@Z",
        );
        let loaded = m.stub("GetModuleHandleW");
        let proc = m.stub("GetProcAddress");
        let dll = m.new_wstr("BCrypt.dll").unwrap();
        let symbol = m.new_cstr("BCryptGenRandom").unwrap();
        let bad = m.new_wstr("unavailable.dll").unwrap();
        let other = m.new_cstr("FlsAlloc").unwrap();
        let err = m.alloc(48).unwrap();
        m.write(err, &[0; 48]).unwrap();
        assert_eq!(m.call(open, &[bad, err]).unwrap(), (-100i64) as u64);
        assert_eq!(m.r32(err + 40).unwrap(), 0x6000000);
        assert_eq!(m.r64(err + 24).unwrap(), 126);
        let explain = m.stub("?Baselib_ErrorState_Explain@il2cpp_baselib@@YAIPEBUBaselib_ErrorState@1@QEADIW4Baselib_ErrorState_ExplainVerbosity@1@@Z");
        let len = m.call(explain, &[err, 0, 0, 1]).unwrap();
        let msg = m.alloc(len + 1).unwrap();
        m.write(msg, &vec![0xaa; len as usize + 1]).unwrap();
        assert_eq!(m.call(explain, &[err, msg, 4, 1]).unwrap(), len);
        assert_eq!(m.read(msg, 5).unwrap(), b"Fai\0\xaa");
        assert_eq!(m.call(explain, &[err, msg, len, 1]).unwrap(), len);
        let text = m.cstr(msg).unwrap();
        assert_eq!(text.len() + 1, len as usize);
        assert!(text.contains("WinError:0000007e"));
        assert_eq!(m.read(msg + len, 1).unwrap(), [0xaa]);
        let previous = m.read(err, 48).unwrap();
        assert_eq!(m.call(open, &[dll, err]).unwrap(), (-100i64) as u64);
        assert_eq!(m.read(err, 48).unwrap(), previous);
        assert_eq!(m.call(loaded, &[dll]).unwrap(), 0);
        m.write(err, &[0; 48]).unwrap();
        let h = m.call(open, &[dll, err]).unwrap();
        assert_ne!(h, 0);
        assert_eq!(m.call(open, &[dll, err]).unwrap(), h);
        let f = m.call(get, &[h, symbol, err]).unwrap();
        assert_ne!(f, 0);
        assert_eq!(m.call(proc, &[h, symbol]).unwrap(), f);
        let out = m.alloc(4112).unwrap();
        m.write(out, &[0x61; 4112]).unwrap();
        assert_eq!(m.call(f, &[0, out, 4100, 4]).unwrap(), 0xc000000d);
        assert_eq!(m.read(out, 4112).unwrap(), vec![0x61; 4112]);
        assert_eq!(m.call(f, &[0, out, 4100, 2]).unwrap(), 0);
        let first = m.read(out, 4100).unwrap();
        assert_eq!(m.call(f, &[0, out, 4100, 2]).unwrap(), 0);
        assert_ne!(m.read(out, 4100).unwrap(), first);
        assert_eq!(m.read(out + 4100, 12).unwrap(), vec![0x61; 12]);
        assert_eq!(m.call(get, &[h, other, err]).unwrap(), 0);
        assert_eq!(m.r32(err + 40).unwrap(), 0x6000001);
        assert_eq!(m.r64(err + 24).unwrap(), 127);
        m.call(close, &[h]).unwrap();
        assert_eq!(m.call(loaded, &[dll]).unwrap(), h);
        m.call(close, &[h]).unwrap();
        assert_eq!(m.call(loaded, &[dll]).unwrap(), 0);
        assert_eq!(m.call(proc, &[h, symbol]).unwrap(), 0);
    }
}

#[test]
fn directory_cursors_and_seeks_do_not_escape_or_clobber_state() {
    struct Directory;
    impl Files for Directory {
        fn read(&self, p: &str) -> Option<Arc<Vec<u8>>> {
            NoFiles.read(p)
        }
        fn stat(&self, p: &str) -> Option<Stat> {
            match p {
                "a" | "a/folder" => Some(Stat::Directory),
                "a/b.txt" => Some(Stat::File(4)),
                "a/亜.TXT" => Some(Stat::File(0x123456789)),
                _ => None,
            }
        }
        fn list(&self, p: &str) -> Vec<String> {
            assert_eq!(p, "a");
            ["b.txt", "folder", "亜.TXT", "../outside"]
                .map(String::from)
                .to_vec()
        }
    }
    for jit in [false, true] {
        let mut m = Machine::new(Box::new(Directory), jit).unwrap();
        m.start().unwrap();
        let mode = m.stub("SetThreadErrorMode");
        let get = m.stub("GetThreadErrorMode");
        let last = m.stub("GetLastError");
        let first = m.stub("FindFirstFileExW");
        let next = m.stub("FindNextFileW");
        let close = m.stub("FindClose");
        let buf = m.alloc(600).unwrap();
        m.write(buf, &[0xdb; 600]).unwrap();
        assert_eq!(m.call(mode, &[1, buf]).unwrap(), 1);
        assert_eq!(m.r32(buf).unwrap(), 0);
        assert_eq!(m.call(mode, &[4, buf]).unwrap(), 0);
        assert_eq!(m.call(last, &[]).unwrap(), 87);
        assert_eq!(m.call(get, &[]).unwrap(), 1);
        assert_eq!(m.call(mode, &[0, buf]).unwrap(), 1);
        assert_eq!(m.r32(buf).unwrap(), 1);
        let path = m.new_wstr(r"C:\game\a\*.txt").unwrap();
        let h = m.call(first, &[path, 1, buf, 0, 0, 2]).unwrap();
        let strict = m.call(first, &[path, 0, buf, 0, 0, 1]).unwrap();
        assert_eq!(m.wstr(buf + 44).unwrap(), "b.txt");
        assert_eq!(m.call(next, &[strict, buf]).unwrap(), 0);
        assert_eq!(m.call(last, &[]).unwrap(), 18);
        assert_eq!(m.call(next, &[h, buf]).unwrap(), 1);
        assert_eq!(m.wstr(buf + 44).unwrap(), "亜.TXT");
        assert_eq!(m.r32(buf + 28).unwrap(), 1);
        assert_eq!(m.r32(buf + 32).unwrap(), 0x23456789);
        assert_eq!(m.read(buf + 592, 8).unwrap(), [0xdb; 8]);
        let dir = m.new_wstr(r"a\*.*").unwrap();
        let dirs = m.call(first, &[dir, 1, buf, 1, 0, 0]).unwrap();
        assert_eq!(m.wstr(buf + 44).unwrap(), "folder");
        assert_eq!(m.r32(buf).unwrap(), 16);
        for handle in [h, strict, dirs] {
            assert_eq!(m.call(close, &[handle]).unwrap(), 1);
            assert_eq!(m.call(next, &[handle, buf]).unwrap(), 0);
            assert_eq!(m.call(last, &[]).unwrap(), 6);
        }
        let p = m.new_wstr(r"..\*").unwrap();
        assert_eq!(m.call(first, &[p, 1, buf, 0, 0, 0]).unwrap(), u64::MAX);
        assert_eq!(m.call(last, &[]).unwrap(), 3);
        let open = m.stub("CreateFileW");
        let seek = m.stub("SetFilePointer");
        let seek_ex = m.stub("SetFilePointerEx");
        let p = m.new_wstr(r"a\b.txt").unwrap();
        let file = m.call(open, &[p, 0x80000000, 0, 0, 3, 0, 0]).unwrap();
        assert_eq!(m.call(seek, &[file, (-2i64) as u64, 0, 2]).unwrap(), 2);
        assert_eq!(m.call(seek_ex, &[file, (-3i64) as u64, buf, 1]).unwrap(), 0);
        assert_eq!(m.call(last, &[]).unwrap(), 131);
        assert_eq!(m.call(seek, &[file, 0, 0, 1]).unwrap(), 2);
        m.w32(buf, 1).unwrap();
        assert_eq!(m.call(seek, &[file, 7, buf, 0]).unwrap(), 7);
        assert_eq!(m.call(seek_ex, &[file, 0, buf, 1]).unwrap(), 1);
        assert_eq!(m.r64(buf).unwrap(), 0x100000007);
    }
}

#[test]
fn guest_adapter_list_is_relocatable_and_scoped_to_the_requested_family() {
    for jit in [false, true] {
        let mut m = Machine::new(Box::new(NoFiles), jit).unwrap();
        m.start().unwrap();
        let query = m.stub("GetAdaptersAddresses");
        let size = m.alloc(4).unwrap();
        assert_eq!(m.call(query, &[1, 0, 0, 0, size]).unwrap(), 87);
        assert_eq!(m.call(query, &[0, 0xc0, 0, 0, size]).unwrap(), 111);
        let len = m.r32(size).unwrap();
        let ptr = m.alloc(u64::from(len) + 8).unwrap();
        m.write(ptr, &vec![0xef; len as usize + 8]).unwrap();
        m.w32(size, len - 1).unwrap();
        assert_eq!(m.call(query, &[0, 0xc0, 0, ptr, size]).unwrap(), 111);
        assert_eq!(m.r32(ptr).unwrap(), 0xefefefef);
        assert_eq!(m.r32(size).unwrap(), len);
        assert_eq!(m.call(query, &[0, 0xc0, 0, ptr, size]).unwrap(), 0);
        assert_eq!(m.r32(ptr + 100).unwrap(), 24);
        assert_eq!(m.r64(ptr + 8).unwrap(), 0);
        assert_eq!(m.r64(ptr + 176).unwrap(), 0);
        assert_eq!(m.r32(ptr + u64::from(len)).unwrap(), 0xefefefef);
        let v4 = m.r64(ptr + 24).unwrap();
        let v6 = m.r64(v4 + 8).unwrap();
        let s4 = m.r64(v4 + 16).unwrap();
        let s6 = m.r64(v6 + 16).unwrap();
        assert_eq!(m.r32(s4 + 4).unwrap(), 0x0100007f);
        assert_eq!(m.r32(s6 + 20).unwrap(), 0x01000000);
        assert_eq!(m.r64(v6 + 8).unwrap(), 0);
        assert_eq!(m.call(query, &[23, 0x31, 0, ptr, size]).unwrap(), 0);
        assert_eq!(m.r64(ptr + 24).unwrap(), 0);
        assert_eq!(m.r64(ptr + 72).unwrap(), 0);
        let prefix = m.r64(ptr + 176).unwrap();
        assert_eq!(m.r32(prefix + 32).unwrap(), 128);
        assert_eq!(m.r64(prefix + 8).unwrap(), 0);
        let get_if = m.stub("GetIfEntry");
        let table = m.alloc(864).unwrap();
        m.w32(table + 860, 42).unwrap();
        m.w32(table + 512, 7).unwrap();
        assert_eq!(m.call(get_if, &[table]).unwrap(), 2);
        let index = m.r32(ptr + 4).unwrap();
        m.w32(table + 512, index).unwrap();
        assert_eq!(m.call(get_if, &[table]).unwrap(), 0);
        assert_eq!(m.r32(table + 516).unwrap(), 24);
        assert_eq!(m.r32(table + 544).unwrap(), 5);
        assert_eq!(m.r32(table + 860).unwrap(), 42);
        let get_params = m.stub("GetNetworkParams");
        assert_eq!(m.call(get_params, &[0, size]).unwrap(), 111);
        assert_eq!(m.r32(size).unwrap(), 600);
        assert_eq!(m.call(get_params, &[table, size]).unwrap(), 0);
        assert_eq!(m.cstr(table).unwrap(), "player");
        assert_eq!(m.r64(table + 264).unwrap(), 0);
    }
}

#[test]
fn sse_square_roots_and_estimates_preserve_lanes_and_special_values() {
    let code = [
        0x0f, 0x10, 0x09, // movups xmm1,[rcx]
        0x66, 0x0f, 0x51, 0xc1, // sqrtpd xmm0,xmm1
        0x0f, 0x11, 0x02, // movups [rdx],xmm0
        0x0f, 0x51, 0x41, 16, // sqrtps xmm0,[rcx+16]
        0x0f, 0x11, 0x42, 16, 0x0f, 0x52, 0x41, 16, // rsqrtps xmm0,[rcx+16]
        0x0f, 0x11, 0x42, 32, 0xf3, 0x0f, 0x52, 0x49, 16, // rsqrtss xmm1,[rcx+16]
        0x0f, 0x11, 0x4a, 48, 0xc3,
    ];
    for jit in [false, true] {
        let (mut m, at) = machine(jit, &code);
        let p = at + 0x2000;
        m.map(p, 4096).unwrap();
        let q = p + 64;
        m.w64(p, 9f64.to_bits()).unwrap();
        m.w64(p + 8, (-0f64).to_bits()).unwrap();
        let values = [4f32.to_bits(), 0x80000001, (-4f32).to_bits(), 0x7f800321];
        m.write(p + 16, &values.map(u32::to_le_bytes).concat())
            .unwrap();
        m.call(at, &[p, q]).unwrap();
        assert_eq!(m.r64(q).unwrap(), 3f64.to_bits());
        assert_eq!(m.r64(q + 8).unwrap(), (-0f64).to_bits());
        let expected = [
            2f32.to_bits(),
            0xffc00000,
            0xffc00000,
            0x7fc00321,
            0.5f32.to_bits(),
            f32::NEG_INFINITY.to_bits(),
            0xffc00000,
            0x7fc00321,
        ];
        assert_eq!(
            m.read(q + 16, 32).unwrap(),
            expected.map(u32::to_le_bytes).concat()
        );
        assert_eq!(m.r32(q + 48).unwrap(), 0.5f32.to_bits());
        assert_eq!(m.read(q + 52, 12).unwrap(), m.read(p + 4, 12).unwrap());
        m.w64(p, (-25f64).to_bits()).unwrap();
        m.w64(p + 8, 0xfff000000000002a).unwrap();
        m.call(at, &[p, q]).unwrap();
        assert_eq!(m.r64(q).unwrap(), 0xfff8000000000000);
        assert_eq!(m.r64(q + 8).unwrap(), 0xfff800000000002a);
    }
}

#[test]
fn guest_processor_times_are_durations_and_include_idle_in_kernel() {
    for jit in [false, true] {
        let (mut m, at) = machine(jit, &[0x48, 0xff, 0xc9, 0x75, 0xfb, 0xc3]);
        let system = m.stub("GetSystemTimes");
        let process = m.stub("GetProcessTimes");
        let thread = m.stub("GetThreadTimes");
        let p = m.alloc(32).unwrap();
        m.call(at, &[5000]).unwrap();
        assert_eq!(m.call(system, &[p, p + 8, p + 16]).unwrap(), 1);
        let idle = m.r64(p).unwrap();
        let kernel = m.r64(p + 8).unwrap();
        let user = m.r64(p + 16).unwrap();
        assert!(kernel >= idle && user > 0);
        assert!(kernel + user <= (m.boot_time.elapsed().as_nanos() * u128::from(m.cpu_count()) / 100) as u64);
        assert_eq!(m.call(system, &[0, 0, 0]).unwrap(), 1);
        assert_eq!(
            m.call(process, &[u64::MAX, p, p + 8, p + 16, p + 24])
                .unwrap(),
            1
        );
        assert_eq!(m.r64(p).unwrap(), m.created);
        assert_eq!(m.r64(p + 8).unwrap(), 0);
        assert!(m.r64(p + 24).unwrap() >= user);
        assert_eq!(
            m.call(thread, &[u64::MAX - 1, p, p + 8, p + 16, p + 24])
                .unwrap(),
            1
        );
        assert_eq!(m.r64(p).unwrap(), m.threads[m.current].created);
        assert!(m.r64(p + 24).unwrap() >= user);
        assert_eq!(m.call(thread, &[0, p, p + 8, p + 16, p + 24]).unwrap(), 0);
        assert_eq!(m.threads[m.current].error, 6);
    }
}

#[test]
fn baselib_timed_acquire_reports_boolean_and_consumes_one_signal() {
    // Worker: mov edx,1 / jmp [rip+5] to Release(handle,1).
    let code = [
        0xba, 1, 0, 0, 0, 0xff, 0x25, 5, 0, 0, 0, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc,
    ];
    for jit in [false, true] {
        let (mut m, at) = machine(jit, &code);
        let timed = m.stub("?Baselib_SystemSemaphore_TryTimedAcquire@il2cpp_baselib@@YA_NUBaselib_SystemSemaphore_Handle@1@I@Z");
        let release = m.stub("?Baselib_SystemSemaphore_Release@il2cpp_baselib@@YAXUBaselib_SystemSemaphore_Handle@1@I@Z");
        m.w64(at + 16, release).unwrap();
        let h = m.handle(Object::Semaphore { count: 1, max: 4 });
        assert_eq!(m.call(timed, &[h, 0]).unwrap(), 1);
        assert_eq!(m.call(timed, &[h, 0]).unwrap(), 0);
        assert_eq!(m.call(timed, &[h, 1]).unwrap(), 0);
        m.spawn(at, h, 1 << 20, false).unwrap();
        assert_eq!(m.call(timed, &[h, 1000]).unwrap(), 1);
        assert_eq!(m.call(timed, &[h, 0]).unwrap(), 0);
        assert_eq!(m.call(timed, &[0, 1]).unwrap(), 0);
    }
}

#[test]
fn retired_heap_pages_reuse_slots_without_aliasing_live_mappings() {
    // Include a second mapping outside the heap. It must keep its bytes.
    let (mut m, _) = machine(true, &[0xc3]);
    let bytes = 8 << 20;
    let first = m.alloc(bytes).unwrap();
    let unit = m.vm.cpu.mem.page_size();
    for offset in (0..bytes).step_by(unit as usize) {
        m.w64(first + offset, offset + 17).unwrap();
    }
    let alias = 0x6_0000_0000;
    let index = m.vm.cpu.mem.get_physical_index(first).unwrap();
    assert!(m.vm.cpu.mem.map_physical(alias, index));
    let initial = m.vm.cpu.mem.total_pages();
    assert!(m.dealloc(first));
    assert!(!m.dealloc(first));
    assert!(m.r64(first).is_err());
    assert_eq!(m.r64(alias).unwrap(), 17);
    for _ in 0..3 {
        let next = m.alloc(bytes).unwrap();
        assert_ne!(next, first);
        for offset in (0..bytes).step_by(unit as usize) {
            assert_eq!(m.r64(next + offset).unwrap(), 0);
            m.w64(next + offset, next + offset).unwrap();
        }
        for offset in (0..bytes).step_by(unit as usize) {
            assert_eq!(m.r64(next + offset).unwrap(), next + offset);
        }
        assert_eq!(m.r64(alias).unwrap(), 17);
        assert!(m.dealloc(next));
    }
    assert!(m.vm.cpu.mem.total_pages() <= initial + 1);
}

#[test]
fn scalar_reads_cross_pages_without_touching_the_next_unmapped_page() {
    let (mut m, _) = machine(false, &[0xc3]);
    let at = m.region(65536).unwrap();
    let end = at + 65536;
    for base in [at + 4093, end - 8] {
        m.w64(base, 0x1122334455667788).unwrap();
        assert_eq!(m.r16(base).unwrap(), 0x7788);
        assert_eq!(m.r32(base).unwrap(), 0x55667788);
        assert_eq!(m.r64(base).unwrap(), 0x1122334455667788);
    }
    assert_eq!(m.scalar::<1>(end - 1).unwrap(), [0x11]);
    assert!(m.r16(end - 1).is_err());
    assert!(m.r64(end - 7).is_err());
}

#[test]
fn rejected_guest_allocations_leave_page_pool_and_address_cursor_intact() {
    let mut m = Machine::new(Box::new(NoFiles), false).unwrap();
    let start = m.alloc(8 << 20).unwrap();
    assert!(m.dealloc(start));
    for len in [u64::MAX, u64::MAX - 0xffff, 1 << 63, 1 << 47] {
        assert!(m.region(len).is_err());
        assert!(m.alloc(len).is_err());
    }
    let next = m.alloc(8 << 20).unwrap();
    assert_eq!(next, start + (8 << 20) + 0x10000);
    assert_eq!(m.r64(next).unwrap(), 0);
}

#[test]
fn jit_reuses_compiled_guest_code_without_a_periodic_second_pass() {
    let (mut m, at) = machine(true, &[0x48, 0x8d, 0x04, 0x11, 0xc3]);
    assert!(m.vm.enable_jit);
    assert_eq!(
        m.vm.enable_recompilation,
        std::env::var_os("CRYSIRROR_GUEST_RECHAIN").as_deref() == Some(std::ffi::OsStr::new("1"))
    );
    assert_eq!(m.call(at, &[11, 7]).unwrap(), 18);
    let entries = m.vm.jit.entry_points.len();
    let count = m.vm.compiled_blocks;
    assert!(entries > 0 && count > 0);
    for i in 0..100 {
        assert_eq!(m.call(at, &[i, 9]).unwrap(), i + 9);
    }
    assert_eq!(m.vm.compiled_blocks, count);
    assert_eq!(m.vm.jit.entry_points.len(), entries);
}

#[cfg(target_os = "macos")]
#[test]
fn compiled_blocks_survive_page_reuse_and_reselection() {
    // Independent, aligned guest functions with distinct observable values.
    let mut code = Vec::new();
    for i in 0..240u32 {
        code.push(0xb8); // mov eax, imm32
        code.extend(i.to_le_bytes());
        code.push(0xc3);
        code.resize((i as usize + 1) * 16, 0xcc);
    }
    let (mut m, at) = machine(true, &code);
    for i in 0..240u64 {
        assert_eq!(m.call(at + i * 16, &[]).unwrap(), i);
        assert_eq!(m.call(at, &[]).unwrap(), 0);
    }
    let slots = m.vm.jit.entry_points.values()
        .map(|&f| (f as usize) >> 12)
        .collect::<std::collections::HashSet<_>>();
    if std::env::var_os("CRYSIRROR_GUEST_SEPARATE_PAGES").is_none() {
        assert!(slots.len() < 120, "{} distinct 4K regions", slots.len());
    } else {
        assert!(slots.len() >= 240);
    }
    for i in (0..240u64).rev() {
        assert_eq!(m.call(at + i * 16, &[]).unwrap(), i);
    }
}

#[test]
fn guest_threads_compute_in_parallel_and_join_on_owner() {
    // mov eax,[rcx]; mov r8d,4000000; inc eax; dec r8d; jnz; mov [rcx],eax; ret
    let code = [
        0x8b, 1, 0x41, 0xb8, 0x00, 0x09, 0x3d, 0, 0xff, 0xc0, 0x41, 0xff, 0xc8, 0x75, 0xf9, 0x89,
        1, 0xc3,
    ];
    let (mut m, at) = machine(true, &code);
    let n = m.cpu_count();
    // Also exercise parallel execution on single-core CI hosts.
    m.test_cpus(n.max(2) as usize);
    let mut cells = Vec::new();
    for i in 0..m.cpu_count() {
        let p = m.region(4096).unwrap();
        m.w32(p, 50 + i).unwrap();
        if i != 0 {
            m.spawn(at, p, 0, false).unwrap();
        }
        cells.push(p);
    }
    let wait = m.stub("WaitForSingleObjectEx");
    assert_eq!(m.call(at, &[cells[0]]).unwrap(), 4_000_050);
    for (i, p) in cells.into_iter().enumerate() {
        if i != 0 {
            let h = m.threads[i].handle;
            assert_eq!(m.call(wait, &[h, 0xffffffff, 0]).unwrap(), 0);
            assert_eq!(m.threads[i].done, Some(4_000_050 + i as u64));
        }
        assert_eq!(m.r32(p).unwrap(), 4_000_050 + i as u32);
    }
    let s = m.cpu_stats();
    eprintln!("{s:?}");
    assert!(
        s.committed >= u64::from(m.cpu_count() - 1)
            && s.instructions >= 1_000_000
            && s.conflicts == 0,
        "{s:?}"
    );
}

#[test]
fn shared_locked_increment_does_not_lose_or_duplicate_writes() {
    // mov r8d,1000000; lock inc dword ptr [rcx]; dec r8d; jnz; ret
    let code = [
        0x41, 0xb8, 0x40, 0x42, 0x0f, 0, 0xf0, 0xff, 1, 0x41, 0xff, 0xc8, 0x75, 0xf8, 0xc3,
    ];
    let (mut m, at) = machine(true, &code);
    m.test_cpus(2);
    let p = m.region(4096).unwrap();
    m.w32(p, 0).unwrap();
    let i = m.spawn(at, p, 0, false).unwrap();
    let wait = m.stub("WaitForSingleObjectEx");
    let h = m.threads[i].handle;
    m.call(at, &[p]).unwrap();
    assert_eq!(m.call(wait, &[h, 0xffffffff, 0]).unwrap(), 0);
    assert_eq!(m.r32(p).unwrap(), 2_000_000);
    assert!(m.cpu_stats().conflicts > 0, "{:?}", m.cpu_stats());
}

#[test]
fn process_affinity_and_processor_groups_match_guest_capacity() {
    let (mut m, _) = machine(true, &[0xc3]);
    let info = m.stub("GetNativeSystemInfo");
    let active = m.stub("GetActiveProcessorCount");
    let max = m.stub("GetMaximumProcessorCount");
    let groups = m.stub("GetActiveProcessorGroupCount");
    let affinity = m.stub("GetProcessAffinityMask");
    let p = m.alloc(64).unwrap();
    for count in [1, 16, 64, 65, 129] {
        m.test_cpus(count);
        let group = count.min(64);
        let mask = u64::MAX >> (64 - group);
        m.call(info, &[p]).unwrap();
        assert_eq!(m.r64(p + 24).unwrap(), mask);
        assert_eq!(m.r32(p + 32).unwrap(), group as u32);
        assert_eq!(m.call(affinity, &[u64::MAX, p, p + 8]).unwrap(), 1);
        assert_eq!(m.r64(p).unwrap(), mask);
        assert_eq!(m.r64(p + 8).unwrap(), mask);
        let n = count.div_ceil(64) as u64;
        assert_eq!(m.call(groups, &[]).unwrap(), n);
        for query in [active, max] {
            assert_eq!(m.call(query, &[65535]).unwrap(), count as u64);
            assert_eq!(
                m.call(query, &[n - 1]).unwrap(),
                count as u64 - (n - 1) * 64
            );
            assert_eq!(m.call(query, &[n]).unwrap(), 0);
            assert_eq!(m.threads[0].error, 87);
        }
    }
}

#[test]
fn worker_import_is_delivered_once_and_consumes_event_once() {
    // A short secondary calls SetEvent while the primary is still in a loop.
    // The worker can return the PC of the import, never the action itself.
    let mut code = vec![
        0x48, 0x83, 0xec, 0x28, 0xff, 0x15, 6, 0, 0, 0, 0x48, 0x83, 0xc4, 0x28, 0xc3, 0xcc,
    ];
    code.extend([0; 8]);
    code.extend([0x48, 0xff, 0xc9, 0x75, 0xfb, 0xc3]);
    let (mut m, at) = machine(true, &code);
    m.test_cpus(2);
    let set = m.stub("SetEvent");
    let index = m.names.iter().position(|v| v == "SetEvent").unwrap();
    m.w64(at + 16, set).unwrap();
    let event = m.handle(Object::Event {
        manual: false,
        set: false,
    });
    m.spawn(at, event, 0, false).unwrap();
    m.call(at + 24, &[2_000_000]).unwrap();
    let wait = m.stub("WaitForSingleObjectEx");
    assert_eq!(m.call(wait, &[event, 0, 0]).unwrap(), 0);
    assert_eq!(m.call(wait, &[event, 0, 0]).unwrap(), 0x102);
    assert_eq!(m.calls[index], 1);
    // After switching to SetEvent the original caller may also retire a
    // loop slice in parallel. Only the kernel action is exactly once.
    assert!(m.cpu_stats().committed >= 1, "{:?}", m.cpu_stats());
}

#[test]
fn worker_missing_page_discards_earlier_writes_and_resumes_on_owner() {
    // inc [rcx]; mov rdx,[rcx+8]; inc [rdx]; ret
    let code = [
        0xff, 1, 0x48, 0x8b, 0x51, 8, 0xff, 2, 0xc3, 0x48, 0xff, 0xc9, 0x75, 0xfb, 0xc3,
    ];
    let (mut m, at) = machine(true, &code);
    m.test_cpus(2);
    let a = m.region(4096).unwrap();
    let b = m.region(4096).unwrap();
    m.w32(a, 10).unwrap();
    m.w64(a + 8, b).unwrap();
    m.w32(b, 20).unwrap();
    m.spawn(at, a, 0, false).unwrap();
    m.call(at + 9, &[2_000_000]).unwrap();
    assert_eq!(m.r32(a).unwrap(), 11);
    assert_eq!(m.r32(b).unwrap(), 21);
    assert_eq!(m.cpu_stats().aborted, 1);
}

#[test]
fn event_can_wake_a_cpu_during_many_short_guest_calls() {
    // A timeout-free waiter is signalled without an intervening host wait.
    // Short calls must share one scheduler budget, or it can never run.
    let (mut m, at) = machine(
        true,
        &[
            0x89, 1, 0xc3, // mov [rcx],eax; ret
            0x48, 0xff, 0xc9, 0x75, 0xfb, 0xc3, // dec rcx; jnz; ret
        ],
    );
    m.test_cpus(2);
    let cell = m.region(4096).unwrap();
    m.w32(cell, 42).unwrap();
    let event = m.handle(Object::Event {
        manual: false,
        set: false,
    });
    let worker = m.spawn(at, cell, 0, false).unwrap();
    m.threads[worker].waiting = Some((
        Wait::Handles {
            handles: vec![event],
            all: false,
        },
        None,
    ));
    let signal = m.stub("SetEvent");
    m.call(signal, &[event]).unwrap();
    for _ in 0..24 {
        m.call(at + 3, &[2000]).unwrap();
    }
    assert_eq!(m.r32(cell).unwrap(), 0);
    assert_eq!(m.cpu_stats().woken, 1);
    assert_eq!(m.cpu_stats().committed, 1);
    let wait = m.stub("WaitForSingleObjectEx");
    assert_eq!(m.call(wait, &[event, 0, 0]).unwrap(), 0x102);
}

#[test]
#[ignore = "manual scaling comparison with a fixed x64 workload"]
fn x64_guest_compute_scaling() {
    // Identical thread and instruction counts across configurations.
    let width = std::thread::available_parallelism().unwrap().get();
    let loops = 32_000_000u32;
    let mut code = [
        0x8b, 1, 0x41, 0xb8, 0, 0, 0, 0, 0xff, 0xc0, 0x41, 0xff, 0xc8, 0x75, 0xf9, 0x89, 1, 0xc3,
    ];
    code[4..8].copy_from_slice(&loops.to_le_bytes());
    let (mut m, at) = machine(true, &code);
    let wait = m.stub("WaitForSingleObjectEx");
    for run in 0..3 {
        let mut tasks = Vec::new();
        for i in 0..width {
            let cell = m.region(4096).unwrap();
            m.w32(cell, i as u32).unwrap();
            let handle = if i == 0 {
                0
            } else {
                let id = m.spawn(at, cell, 0, false).unwrap();
                m.threads[id].handle
            };
            tasks.push((cell, handle));
        }
        let start = std::time::Instant::now();
        m.call(at, &[tasks[0].0]).unwrap();
        for (i, (cell, handle)) in tasks.into_iter().enumerate() {
            if handle != 0 {
                assert_eq!(m.call(wait, &[handle, 0xffffffff, 0]).unwrap(), 0);
            }
            assert_eq!(m.r32(cell).unwrap(), loops + i as u32);
        }
        eprintln!(
            "run={run} cpus={} tasks={width} ms={:.2} {:?}",
            m.cpu_count(),
            start.elapsed().as_secs_f64() * 1000.0,
            m.cpu_stats()
        );
    }
}

#[test]
fn guest_auto_selection_requires_an_amd64_pe32_plus_image() {
    let image = build_mock_pe64(&["il2cpp_init"]);
    assert!(Machine::supports_image(&image));
    for n in 0..0x9a {
        assert!(!Machine::supports_image(&image[..n]));
    }
    for (at, bytes) in [
        (0, &b"XX"[..]),
        (0x3c, &[0xff; 4][..]),
        (0x80, &b"bad!"[..]),
        (0x84, &[0x64, 0xaa][..]), // ARM64 also has a PE32+ header.
        (0x84, &[0x4c, 1][..]), // i386
        (0x98, &[0x0b, 1][..]), // PE32
    ] {
        let mut other = image.clone();
        other[at..at + bytes.len()].copy_from_slice(bytes);
        assert!(!Machine::supports_image(&other));
    }
}
