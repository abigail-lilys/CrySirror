// SPDX-License-Identifier: MPL-2.0
//! End-to-end test of the IL2CPP guest x64 JIT bridge against CrySirror's real
//! Unity native engine (`Engine`, `World`, `bind::install`) and CLR metadata.
use super::engine_calls::{ActiveGuard, GuestBridge};
use super::metadata;
use crate::native::session::empty_engine;
use crysirror_dotnet::clr::{Runtime, RuntimeConfig, Value, runtime::MethodKey};
use crysirror_guest_x64::{Files, Machine, Out, Stat, il2cpp::Il2Cpp};
use glam::Vec3;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

struct NoFiles;
impl Files for NoFiles {
    fn read(&self, _: &str) -> Option<Arc<Vec<u8>>> {
        None
    }
    fn stat(&self, _: &str) -> Option<Stat> {
        None
    }
}

#[derive(Clone)]
struct MockField {
    ptr: u64,
    name: &'static str,
    ty: u64,
    flags: u32,
    offset: u32,
}

#[derive(Clone)]
struct MockMethod {
    ptr: u64,
    name: &'static str,
    flags: u32,
    return_type: u64,
    params: Vec<u64>,
}

#[derive(Clone)]
struct MockClass {
    ptr: u64,
    image: u64,
    ns: &'static str,
    name: &'static str,
    parent: u64,
    flags: u32,
    is_valuetype: bool,
    ty: u64,
    fields: Vec<MockField>,
    methods: Vec<MockMethod>,
}

#[derive(Clone)]
struct MockType {
    kind: u32,
    byref: bool,
    name: &'static str,
    class: u64,
}

#[derive(Default)]
struct MockState {
    images: Vec<(&'static str, u64, u64)>, // (name, asm_ptr, img_ptr)
    classes: HashMap<u64, MockClass>,
    types: HashMap<u64, MockType>,
    icalls: HashMap<String, u64>,
    objects: HashMap<u64, u64>,    // guest_obj -> class_ptr
    handles: HashMap<u64, u64>,    // handle -> guest_obj
    strings: HashMap<u64, Vec<u16>>, // guest_str -> utf16
    next_handle: u64,
    cstr_cache: HashMap<String, u64>,
}

impl MockState {
    fn cstr(&mut self, m: &mut Machine, s: &str) -> u64 {
        if let Some(&p) = self.cstr_cache.get(s) {
            return p;
        }
        let p = m.new_cstr(s).unwrap();
        self.cstr_cache.insert(s.to_owned(), p);
        p
    }
}

fn build_mock_pe64(exports: &[&str], extra_strings: &[&str]) -> Vec<u8> {
    let mut img = vec![0u8; 0x8000];
    let w16 = |b: &mut [u8], o: usize, v: u16| b[o..o + 2].copy_from_slice(&v.to_le_bytes());
    let w32 = |b: &mut [u8], o: usize, v: u32| b[o..o + 4].copy_from_slice(&v.to_le_bytes());
    let w64 = |b: &mut [u8], o: usize, v: u64| b[o..o + 8].copy_from_slice(&v.to_le_bytes());

    img[0..2].copy_from_slice(b"MZ");
    w32(&mut img, 0x3c, 0x80);
    img[0x80..0x84].copy_from_slice(b"PE\0\0");
    w16(&mut img, 0x84, 0x8664);
    w16(&mut img, 0x86, 2);
    w16(&mut img, 0x94, 0xf0);
    w16(&mut img, 0x98, 0x20b);
    w32(&mut img, 0x98 + 16, 0x1000);
    w64(&mut img, 0x98 + 24, 0x1_8000_0000);
    w32(&mut img, 0x98 + 56, 0x8000);
    w32(&mut img, 0x98 + 60, 0x400);
    w32(&mut img, 0x98 + 112, 0x2000);
    w32(&mut img, 0x98 + 116, 0x1000);
    w32(&mut img, 0x98 + 120, 0x3000);
    w32(&mut img, 0x98 + 124, 0x1000);

    let sec0 = 0x188;
    img[sec0..sec0 + 5].copy_from_slice(b".text");
    w32(&mut img, sec0 + 8, 0x1000);
    w32(&mut img, sec0 + 12, 0x1000);
    w32(&mut img, sec0 + 16, 0x1000);
    w32(&mut img, sec0 + 20, 0x1000);
    w32(&mut img, sec0 + 36, 0x6000_0020);

    let sec1 = sec0 + 40;
    img[sec1..sec1 + 6].copy_from_slice(b".rdata");
    w32(&mut img, sec1 + 8, 0x6000);
    w32(&mut img, sec1 + 12, 0x2000);
    w32(&mut img, sec1 + 16, 0x6000);
    w32(&mut img, sec1 + 20, 0x2000);
    w32(&mut img, sec1 + 36, 0xc000_0040);

    // DllMain: mov eax, 1; ret
    img[0x1000..0x1006].copy_from_slice(&[0xb8, 1, 0, 0, 0, 0xc3]);

    let dll_name_rva = 0x3040u32;
    img[0x3040..0x3049].copy_from_slice(b"mock.dll\0");
    let ilt_rva = 0x3100u32;
    let iat_rva = 0x3800u32;
    w32(&mut img, 0x3000, ilt_rva);
    w32(&mut img, 0x3000 + 12, dll_name_rva);
    w32(&mut img, 0x3000 + 16, iat_rva);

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
        let thunk_rva = 0x1010 + (i as u32) * 8;
        let iat_slot_rva = iat_rva + (i as u32) * 8;
        let disp = (iat_slot_rva as i32) - (thunk_rva as i32 + 6);
        let t = thunk_rva as usize;
        img[t] = 0xff;
        img[t + 1] = 0x25;
        img[t + 2..t + 6].copy_from_slice(&disp.to_le_bytes());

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

    let mut sig_cursor = 0x6000usize;
    for s in extra_strings {
        img[sig_cursor..sig_cursor + s.len()].copy_from_slice(s.as_bytes());
        sig_cursor += s.len() + 1;
    }
    img
}

#[test]
fn unity_il2cpp_guest_jit_bridges_metadata_and_engine_calls_end_to_end() {
    let icall_sigs = [
        "UnityEngine.Time::get_time()",
        "UnityEngine.GameObject::Internal_CreateGameObject(UnityEngine.GameObject,System.String)",
        "UnityEngine.GameObject::get_transform()",
        "UnityEngine.Transform::set_position_Injected(UnityEngine.Vector3&)",
        "UnityEngine.Transform::get_position_Injected(UnityEngine.Vector3&)",
        "UnityEngine.Object::GetName(UnityEngine.Object)",
        "UnityEngine.TestOps::MakeVec(System.Single,System.Single,System.Single)",
        "UnityEngine.TestOps::Overload(System.Int32)",
        "UnityEngine.TestOps::Overload(System.String)",
        "UnityEngine.TestOps::Fail()",
        "UnityEngine.TestOps::EchoSpan(UnityEngine.Bindings.ManagedSpanWrapper&,UnityEngine.Bindings.ManagedSpanWrapper&)",
        "UnityEngine.U2D.SpriteRendererDataAccessExtensions::SetBoneTransforms_Injected(System.IntPtr,System.Void*,System.Int32)",
        "UnityEngine.U2D.SpriteRendererDataAccessExtensions::SetBoneTransformsArray(UnityEngine.SpriteRenderer[],System.Void*,System.Void*,System.Void*,System.Int32)",
    ];
    let exports = [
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
        "il2cpp_class_get_parent",
        "il2cpp_class_get_declaring_type",
        "il2cpp_class_get_flags",
        "il2cpp_class_is_valuetype",
        "il2cpp_class_is_enum",
        "il2cpp_class_is_interface",
        "il2cpp_class_get_interfaces",
        "il2cpp_class_get_fields",
        "il2cpp_field_get_name",
        "il2cpp_field_get_type",
        "il2cpp_field_get_flags",
        "il2cpp_field_get_offset",
        "il2cpp_class_get_field_from_name",
        "il2cpp_class_get_methods",
        "il2cpp_method_get_name",
        "il2cpp_method_get_flags",
        "il2cpp_method_get_param_count",
        "il2cpp_method_get_param",
        "il2cpp_method_get_return_type",
        "il2cpp_class_get_method_from_name",
        "il2cpp_type_get_name",
        "il2cpp_type_get_type",
        "il2cpp_type_is_byref",
        "il2cpp_class_from_type",
        "il2cpp_class_get_type",
        "il2cpp_class_value_size",
        "il2cpp_object_header_size",
        "il2cpp_object_unbox",
        "il2cpp_format_exception",
        "il2cpp_format_stack_trace",
        "il2cpp_object_new",
        "il2cpp_object_get_class",
        "il2cpp_object_get_virtual_method",
        "il2cpp_gchandle_new",
        "il2cpp_gchandle_get_target",
        "il2cpp_gchandle_free",
        "il2cpp_string_new_utf16",
        "il2cpp_string_length",
        "il2cpp_string_chars",
        "il2cpp_add_internal_call",
        "il2cpp_resolve_icall",
        "il2cpp_runtime_invoke",
        "il2cpp_get_corlib",
        "il2cpp_class_get_image",
        "il2cpp_exception_from_name_msg",
        "il2cpp_raise_exception",
        "il2cpp_free",
    ];

    let pe = build_mock_pe64(&exports, &icall_sigs);
    let mut m = Machine::new(Box::new(NoFiles), true).unwrap();
    m.load(&pe, "GameAssembly.dll").unwrap();

    // Allocate mock metadata addresses in guest memory.
    let state = Arc::new(Mutex::new(MockState {
        next_handle: 1,
        ..Default::default()
    }));

    // Guest-side scratch area for Awake() outputs and icall pointer table:
    // +0x00: time (f32)
    // +0x04..+0x10: out_pos (3x f32)
    // +0x10: in_pos (3x f32 = 1.5, 2.5, -3.25)
    // +0x20: out_name_str (u64)
    // +0x28: fresh_go (u64)
    // +0x30: hero_str (u64)
    // +0x38: out_transform (u64)
    // +0x40..+0x4c: sret_vec (3x f32 returned by MakeVec via hidden RCX)
    // +0x50: overload_int_res (i32)
    // +0x58: overload_str_res (i32)
    // +0x60: raised_exc_ptr (u64)
    // +0x70..+0x80: in_span (ManagedSpanWrapper { begin, length })
    // +0x80..+0x90: out_span (ManagedSpanWrapper { begin, length })
    let scratch = m.alloc(0x100).unwrap();
    m.write(scratch + 0x10, &1.5f32.to_le_bytes()).unwrap();
    m.write(scratch + 0x14, &2.5f32.to_le_bytes()).unwrap();
    m.write(scratch + 0x18, &(-3.25f32).to_le_bytes()).unwrap();
    let utf16_hi: Vec<u8> = "Hi6000".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let in_span_buf = m.alloc(utf16_hi.len() as u64).unwrap();
    m.write(in_span_buf, &utf16_hi).unwrap();
    m.w64(scratch + 0x70, in_span_buf).unwrap();
    m.w32(scratch + 0x78, 6).unwrap();

    let icall_table = m.alloc(0x80).unwrap(); // 13 function pointers at +0..+96

    // Real x86-64 guest code for `TestScript::Awake(this)` executed under Cranelift JIT:
    //   push rbx; push r12; push r13; sub rsp, 0x20
    //   mov rbx, scratch
    //   mov r12, icall_table
    //   call [r12 + 0]                       ; Time::get_time() -> xmm0
    //   movss [rbx + 0], xmm0
    //   mov rcx, [rbx + 0x28]                ; fresh_go
    //   mov rdx, [rbx + 0x30]                ; "Hero" string
    //   call [r12 + 8]                       ; GameObject::Internal_CreateGameObject(go, "Hero")
    //   mov rcx, [rbx + 0x28]                ; fresh_go
    //   call [r12 + 16]                      ; GameObject::get_transform(go) -> rax
    //   mov r13, rax
    //   mov [rbx + 0x38], r13
    //   mov rcx, r13                         ; transform
    //   lea rdx, [rbx + 0x10]                ; &in_pos
    //   call [r12 + 24]                      ; Transform::set_position_Injected(tr, ref pos)
    //   mov rcx, r13                         ; transform
    //   lea rdx, [rbx + 0x04]                ; &out_pos
    //   call [r12 + 32]                      ; Transform::get_position_Injected(tr, out pos)
    //   mov rcx, [rbx + 0x28]                ; fresh_go
    //   call [r12 + 40]                      ; Object::GetName(go) -> rax
    //   mov [rbx + 0x20], rax
    //   xor eax, eax
    //   add rsp, 0x20; pop r13; pop r12; pop rbx; ret
    let awake_code_at = m.region(0x1000).unwrap();
    let mut code = vec![
        0x53, // push rbx
        0x41, 0x54, // push r12
        0x41, 0x55, // push r13
        0x48, 0x83, 0xec, 0x20, // sub rsp, 0x20
        0x48, 0xbb, // mov rbx, scratch
    ];
    code.extend(scratch.to_le_bytes());
    code.extend([0x49, 0xbc]); // mov r12, icall_table
    code.extend(icall_table.to_le_bytes());
    code.extend([
        0x41, 0xff, 0x14, 0x24, // call [r12]
        0xf3, 0x0f, 0x11, 0x03, // movss [rbx], xmm0
        0x48, 0x8b, 0x4b, 0x28, // mov rcx, [rbx+0x28]
        0x48, 0x8b, 0x53, 0x30, // mov rdx, [rbx+0x30]
        0x41, 0xff, 0x54, 0x24, 0x08, // call [r12+8]
        0x48, 0x8b, 0x4b, 0x28, // mov rcx, [rbx+0x28]
        0x41, 0xff, 0x54, 0x24, 0x10, // call [r12+16]
        0x49, 0x89, 0xc5, // mov r13, rax
        0x4c, 0x89, 0x6b, 0x38, // mov [rbx+0x38], r13
        0x4c, 0x89, 0xe9, // mov rcx, r13
        0x48, 0x8d, 0x53, 0x10, // lea rdx, [rbx+0x10]
        0x41, 0xff, 0x54, 0x24, 0x18, // call [r12+24]
        0x4c, 0x89, 0xe9, // mov rcx, r13
        0x48, 0x8d, 0x53, 0x04, // lea rdx, [rbx+0x04]
        0x41, 0xff, 0x54, 0x24, 0x20, // call [r12+32]
        0x48, 0x8b, 0x4b, 0x28, // mov rcx, [rbx+0x28]
        0x41, 0xff, 0x54, 0x24, 0x28, // call [r12+40]
        0x48, 0x89, 0x43, 0x20, // mov [rbx+0x20], rax
        // Call MakeVec(1.5, 2.5, -3.25) -> Vector3 via hidden sret in RCX:
        //   lea rcx, [rbx+0x40]
        //   movss xmm1, [rbx+0x10]
        //   movss xmm2, [rbx+0x14]
        //   movss xmm3, [rbx+0x18]
        //   call [r12+48]
        0x48, 0x8d, 0x4b, 0x40,
        0xf3, 0x0f, 0x10, 0x4b, 0x10,
        0xf3, 0x0f, 0x10, 0x53, 0x14,
        0xf3, 0x0f, 0x10, 0x5b, 0x18,
        0x41, 0xff, 0x54, 0x24, 0x30,
        // Call Overload(int 21) -> 42:
        0x48, 0xc7, 0xc1, 21, 0, 0, 0,
        0x41, 0xff, 0x54, 0x24, 0x38,
        0x89, 0x43, 0x50, // mov [rbx+0x50], eax
        // Call Overload("Hero") -> 4:
        0x48, 0x8b, 0x4b, 0x30,
        0x41, 0xff, 0x54, 0x24, 0x40,
        0x89, 0x43, 0x58, // mov [rbx+0x58], eax
        // Call Fail() -> tail-calls il2cpp_raise_exception(exc) which records exc in [rbx+0x60] and returns:
        0x41, 0xff, 0x54, 0x24, 0x48,
        // Call EchoSpan(ref in_span, out out_span):
        0x48, 0x8d, 0x4b, 0x70, // lea rcx, [rbx+0x70]
        0x48, 0x8d, 0x93, 0x80, 0x00, 0x00, 0x00, // lea rdx, [rbx+0x80]
        0x41, 0xff, 0x54, 0x24, 0x50, // call [r12+80]
        0x31, 0xc0, // xor eax, eax
        0x48, 0x83, 0xc4, 0x20, // add rsp, 0x20
        0x41, 0x5d, // pop r13
        0x41, 0x5c, // pop r12
        0x5b, // pop rbx
        0xc3, // ret
    ]);
    m.write(awake_code_at, &code).unwrap();
    m.executable(awake_code_at, 0x1000).unwrap();

    // Populate mock IL2CPP images/types/classes/fields/methods.
    let (
        asm_list,
        cls_obj,
        cls_go,
        cls_comp,
        cls_behav,
        cls_mono,
        cls_tr,
        cls_vec3,
        cls_time,
        cls_script,
    ) = {
        let mut st = state.lock().unwrap();
        let asm_list = m.alloc(16).unwrap();
        let (asm_core, img_core) = (0x1001, 0x2001);
        let (asm_game, img_game) = (0x1002, 0x2002);
        m.w64(asm_list, asm_core).unwrap();
        m.w64(asm_list + 8, asm_game).unwrap();
        st.images = vec![
            ("UnityEngine.CoreModule.dll", asm_core, img_core),
            ("Assembly-CSharp.dll", asm_game, img_game),
        ];

        // Il2CppType* IDs
        let ty_void = 0x3001;
        let ty_f32 = 0x3002;
        let ty_intptr = 0x3003;
        let ty_str = 0x3004;
        let ty_i32 = 0x3005;
        let ptr = m.alloc(16).unwrap();
        let ptr_ref = m.alloc(16).unwrap();
        let ptr_void = m.alloc(16).unwrap();
        m.w64(ptr_void, ty_void).unwrap();
        m.w64(ptr, ty_i32).unwrap();
        m.w64(ptr_ref, ptr).unwrap();
        let ty_obj = 0x3010;
        let ty_go = 0x3011;
        let ty_comp = 0x3012;
        let ty_behav = 0x3013;
        let ty_mono = 0x3014;
        let ty_tr = 0x3015;
        let ty_vec3 = 0x3016;
        let ty_vec3_ref = 0x3017;
        let ty_time = 0x3018;
        let ty_script = 0x3019;
        let ty_ops = 0x301a;
        let ty_box = 0x301b;
        let ty_span = 0x301c;
        let ty_span_ref = 0x301d;

        let (
            cls_obj,
            cls_go,
            cls_comp,
            cls_behav,
            cls_mono,
            cls_tr,
            cls_vec3,
            cls_time,
            cls_script,
            cls_ops,
            cls_box,
            cls_span,
        ) = (
            0x4001, 0x4002, 0x4003, 0x4004, 0x4005, 0x4006, 0x4007, 0x4008, 0x4009, 0x400a, 0x400b,
            0x400c,
        );

        for (id, t) in [
            (ty_void, MockType { kind: 0x01, byref: false, name: "System.Void", class: 0 }),
            (ty_f32, MockType { kind: 0x0c, byref: false, name: "System.Single", class: 0 }),
            (ty_intptr, MockType { kind: 0x18, byref: false, name: "System.IntPtr", class: 0 }),
            (ty_str, MockType { kind: 0x0e, byref: false, name: "System.String", class: 0 }),
            (ptr_void, MockType { kind: 0x0f, byref: false, name: "System.Void*", class: 0 }),
            (ptr, MockType { kind: 0x0f, byref: false, name: "System.Int32*", class: 0 }),
            (ptr_ref, MockType { kind: 0x0f, byref: true, name: "System.Int32**&", class: 0 }),
            (ty_i32, MockType { kind: 0x08, byref: false, name: "System.Int32", class: 0 }),
            (ty_obj, MockType { kind: 0x12, byref: false, name: "UnityEngine.Object", class: cls_obj }),
            (ty_go, MockType { kind: 0x12, byref: false, name: "UnityEngine.GameObject", class: cls_go }),
            (ty_comp, MockType { kind: 0x12, byref: false, name: "UnityEngine.Component", class: cls_comp }),
            (ty_behav, MockType { kind: 0x12, byref: false, name: "UnityEngine.Behaviour", class: cls_behav }),
            (ty_mono, MockType { kind: 0x12, byref: false, name: "UnityEngine.MonoBehaviour", class: cls_mono }),
            (ty_tr, MockType { kind: 0x12, byref: false, name: "UnityEngine.Transform", class: cls_tr }),
            (ty_vec3, MockType { kind: 0x11, byref: false, name: "UnityEngine.Vector3", class: cls_vec3 }),
            (ty_vec3_ref, MockType { kind: 0x11, byref: true, name: "UnityEngine.Vector3&", class: cls_vec3 }),
            (ty_time, MockType { kind: 0x12, byref: false, name: "UnityEngine.Time", class: cls_time }),
            (ty_script, MockType { kind: 0x12, byref: false, name: "TestScript", class: cls_script }),
            (ty_ops, MockType { kind: 0x12, byref: false, name: "UnityEngine.TestOps", class: cls_ops }),
            (ty_box, MockType { kind: 0x12, byref: false, name: "Game.Boxed`1", class: cls_box }),
            (ty_span, MockType { kind: 0x11, byref: false, name: "UnityEngine.Bindings.ManagedSpanWrapper", class: cls_span }),
            (0x301e, MockType { kind: 0x11, byref: false, name: "UnityEngine.OwnerView", class: 0x400d }),
            (ty_span_ref, MockType { kind: 0x11, byref: true, name: "UnityEngine.Bindings.ManagedSpanWrapper&", class: cls_span }),
        ] {
            st.types.insert(id, t);
        }

        st.classes.insert(
            cls_obj,
            MockClass {
                ptr: cls_obj,
                image: img_core,
                ns: "UnityEngine",
                name: "Object",
                parent: 0,
                flags: 0x0000_0001,
                is_valuetype: false,
                ty: ty_obj,
                fields: vec![MockField {
                    ptr: 0x5001,
                    name: "m_CachedPtr",
                    ty: ty_intptr,
                    flags: 0x0001,
                    offset: 16,
                }],
                methods: vec![MockMethod {
                    ptr: 0x6001,
                    name: "GetName",
                    flags: 0x0016, // static
                    return_type: ty_str,
                    params: vec![ty_obj],
                }],
            },
        );
        st.classes.insert(
            cls_go,
            MockClass {
                ptr: cls_go,
                image: img_core,
                ns: "UnityEngine",
                name: "GameObject",
                parent: cls_obj,
                flags: 0x0000_0001,
                is_valuetype: false,
                ty: ty_go,
                fields: vec![],
                methods: vec![
                    MockMethod {
                        ptr: 0x6002,
                        name: "Internal_CreateGameObject",
                        flags: 0x0016, // static
                        return_type: ty_void,
                        params: vec![ty_go, ty_str],
                    },
                    MockMethod {
                        ptr: 0x6003,
                        name: "get_transform",
                        flags: 0x0006, // instance
                        return_type: ty_tr,
                        params: vec![],
                    },
                ],
            },
        );
        st.classes.insert(
            cls_comp,
            MockClass {
                ptr: cls_comp,
                image: img_core,
                ns: "UnityEngine",
                name: "Component",
                parent: cls_obj,
                flags: 0x0000_0001,
                is_valuetype: false,
                ty: ty_comp,
                fields: vec![],
                methods: vec![],
            },
        );
        st.classes.insert(
            cls_behav,
            MockClass {
                ptr: cls_behav,
                image: img_core,
                ns: "UnityEngine",
                name: "Behaviour",
                parent: cls_comp,
                flags: 0x0000_0001,
                is_valuetype: false,
                ty: ty_behav,
                fields: vec![],
                methods: vec![],
            },
        );
        st.classes.insert(
            cls_mono,
            MockClass {
                ptr: cls_mono,
                image: img_core,
                ns: "UnityEngine",
                name: "MonoBehaviour",
                parent: cls_behav,
                flags: 0x0000_0001,
                is_valuetype: false,
                ty: ty_mono,
                fields: vec![],
                methods: vec![],
            },
        );
        st.classes.insert(
            cls_tr,
            MockClass {
                ptr: cls_tr,
                image: img_core,
                ns: "UnityEngine",
                name: "Transform",
                parent: cls_comp,
                flags: 0x0000_0001,
                is_valuetype: false,
                ty: ty_tr,
                fields: vec![],
                methods: vec![
                    MockMethod {
                        ptr: 0x6004,
                        name: "set_position_Injected",
                        flags: 0x0006, // instance
                        return_type: ty_void,
                        params: vec![ty_vec3_ref],
                    },
                    MockMethod {
                        ptr: 0x6005,
                        name: "get_position_Injected",
                        flags: 0x0006, // instance
                        return_type: ty_void,
                        params: vec![ty_vec3_ref],
                    },
                ],
            },
        );
        st.classes.insert(0x400d, MockClass {
            ptr: 0x400d, image: img_core, ns: "UnityEngine", name: "OwnerView",
            parent: 0, flags: 0x109, is_valuetype: true, ty: 0x301e,
            fields: vec![MockField {
                ptr: 0x5022, name: "owner", ty: ty_go, flags: 0x0006, offset: 16,
            }],
            methods: vec![],
        });
        st.classes.insert(
            cls_vec3,
            MockClass {
                ptr: cls_vec3,
                image: img_core,
                ns: "UnityEngine",
                name: "Vector3",
                parent: 0,
                flags: 0x0000_0109, // Sequential | Sealed | Public
                is_valuetype: true,
                ty: ty_vec3,
                fields: vec![
                    MockField { ptr: 0x5010, name: "x", ty: ty_f32, flags: 0x0006, offset: 16 },
                    MockField { ptr: 0x5011, name: "y", ty: ty_f32, flags: 0x0006, offset: 20 },
                    MockField { ptr: 0x5012, name: "z", ty: ty_f32, flags: 0x0006, offset: 24 },
                ],
                methods: vec![],
            },
        );
        st.classes.insert(
            cls_time,
            MockClass {
                ptr: cls_time,
                image: img_core,
                ns: "UnityEngine",
                name: "Time",
                parent: 0,
                flags: 0x0000_0001,
                is_valuetype: false,
                ty: ty_time,
                fields: vec![],
                methods: vec![MockMethod {
                    ptr: 0x6006,
                    name: "get_time",
                    flags: 0x0016, // static
                    return_type: ty_f32,
                    params: vec![],
                }],
            },
        );
        st.classes.insert(
            cls_script,
            MockClass {
                ptr: cls_script,
                image: img_game,
                ns: "",
                name: "TestScript",
                parent: cls_mono,
                flags: 0x0000_0001,
                is_valuetype: false,
                ty: ty_script,
                fields: vec![],
                methods: vec![MockMethod {
                    ptr: 0x60f0,
                    name: "PointerSignature",
                    flags: 0x0016,
                    return_type: ptr,
                    params: vec![ptr_ref, ptr_void],
                }, MockMethod {
                    ptr: 0x6010,
                    name: "Awake",
                    flags: 0x0006, // instance
                    return_type: ty_void,
                    params: vec![],
                }],
            },
        );
        st.classes.insert(
            cls_ops,
            MockClass {
                ptr: cls_ops,
                image: img_core,
                ns: "UnityEngine",
                name: "TestOps",
                parent: 0,
                flags: 0x0000_0001,
                is_valuetype: false,
                ty: ty_ops,
                fields: vec![],
                methods: vec![
                    MockMethod {
                        ptr: 0x6020,
                        name: "MakeVec",
                        flags: 0x0016, // static
                        return_type: ty_vec3,
                        params: vec![ty_f32, ty_f32, ty_f32],
                    },
                    MockMethod {
                        ptr: 0x6021,
                        name: "Overload",
                        flags: 0x0016, // static
                        return_type: ty_i32,
                        params: vec![ty_i32],
                    },
                    MockMethod {
                        ptr: 0x6022,
                        name: "Overload",
                        flags: 0x0016, // static
                        return_type: ty_i32,
                        params: vec![ty_str],
                    },
                    MockMethod {
                        ptr: 0x6023,
                        name: "Fail",
                        flags: 0x0016, // static
                        return_type: ty_void,
                        params: vec![],
                    },
                    MockMethod {
                        ptr: 0x6024,
                        name: "EchoSpan",
                        flags: 0x0016, // static
                        return_type: ty_void,
                        params: vec![ty_span_ref, ty_span_ref],
                    },
                ],
            },
        );
        st.classes.insert(
            cls_span,
            MockClass {
                ptr: cls_span,
                image: img_core,
                ns: "UnityEngine.Bindings",
                name: "ManagedSpanWrapper",
                parent: 0,
                flags: 0x0000_0109, // Sequential | Sealed | Public
                is_valuetype: true,
                ty: ty_span,
                fields: vec![
                    MockField { ptr: 0x5020, name: "begin", ty: ty_intptr, flags: 0x0006, offset: 16 },
                    MockField { ptr: 0x5021, name: "length", ty: ty_i32, flags: 0x0006, offset: 24 },
                ],
                methods: vec![],
            },
        );
        st.classes.insert(
            cls_box,
            MockClass {
                ptr: cls_box,
                image: img_game,
                ns: "Game",
                name: "Boxed`1",
                parent: 0,
                flags: 0x0000_0001,
                is_valuetype: false,
                ty: ty_box,
                fields: vec![],
                methods: vec![],
            },
        );
        let mut resource = st.classes[&cls_box].clone();
        resource.ptr = 0x4092;
        resource.ty = 0x3092;
        resource.name = "NativeResource";
        resource.fields = vec![MockField { ptr: 0x5059, name: "m_Ptr", ty: ty_intptr, flags: 6, offset: 32 }];
        st.types.insert(resource.ty, MockType { kind: 0x12, byref: false, name: "Game.NativeResource", class: resource.ptr });
        let mut operation = resource.clone();
        operation.ptr = 0x40c1;
        operation.ty = 0x30c1;
        operation.ns = "UnityEngine";
        operation.name = "AsyncOperation";
        operation.fields[0].ptr = 0x50c1;
        st.types.insert(operation.ty, MockType { kind: 0x12, byref: false, name: "UnityEngine.AsyncOperation", class: operation.ptr });
        st.classes.insert(operation.ptr, operation);
        st.classes.insert(resource.ptr, resource);
        let mut keyword = st.classes[&cls_vec3].clone();
        keyword.ptr = 0x4096;
        keyword.ns = "UnityEngine.Rendering";
        keyword.name = "GlobalKeyword";
        keyword.fields = vec![
            MockField { ptr: 0x5056, name: "m_Index", ty: ty_i32, flags: 6, offset: 24 },
            MockField { ptr: 0x5055, name: "m_Name", ty: ty_str, flags: 6, offset: 16 },
        ];
        keyword.ty = 0x3096;
        st.types.insert(keyword.ty, MockType { kind: 0x11, byref: false, name: "UnityEngine.Rendering.GlobalKeyword", class: keyword.ptr });
        st.classes.insert(keyword.ptr, keyword);
        let mut pair = st.classes[&cls_vec3].clone();
        pair.ptr = 0x40f5;
        pair.name = "KeywordPair";
        pair.ty = 0x30f5;
        pair.fields = vec![
            MockField { ptr: 0x50f7, name: "first", ty: ty_i32, flags: 6, offset: 16 },
            MockField { ptr: 0x50f8, name: "keyword", ty: 0x3096, flags: 6, offset: 24 },
            MockField { ptr: 0x50f9, name: "last", ty: ty_i32, flags: 6, offset: 40 },
        ];
        st.types.insert(pair.ty, MockType { kind: 0x11, byref: false, name: "UnityEngine.KeywordPair", class: pair.ptr });
        st.classes.insert(pair.ptr, pair);
        // TextCore.FontReference as reported by the 2021.3.33 Win64 player.
        let mut font = st.classes[&cls_vec3].clone();
        font.ptr = 0x40f0;
        font.ty = 0x30f0;
        font.ns = "UnityEngine.TextCore.LowLevel";
        font.name = "FontReference";
        font.fields = vec![
            MockField { ptr: 0x50f0, name: "familyName", ty: ty_str, flags: 6, offset: 16 },
            MockField { ptr: 0x50f1, name: "styleName", ty: ty_str, flags: 6, offset: 24 },
            MockField { ptr: 0x50f2, name: "faceIndex", ty: ty_i32, flags: 6, offset: 32 },
            MockField { ptr: 0x50f3, name: "filePath", ty: ty_str, flags: 6, offset: 40 },
        ];
        st.types.insert(font.ty, MockType { kind: 0x11, byref: false, name: "UnityEngine.TextCore.LowLevel.FontReference", class: font.ptr });
        st.classes.insert(font.ptr, font);
        // Unity 2023.1–6000.4 skinning declarations from the CoreModule.
        // As with ManagedSpanWrapper, this is a mixed ABI fixture, not a game.
        for (class, name, base, full) in [
            (0x40e1, "SpriteRenderer", cls_comp, "UnityEngine.SpriteRenderer"),
            (0x40e2, "Sprite", cls_obj, "UnityEngine.Sprite"),
            (0x40e3, "Material", cls_obj, "UnityEngine.Material"),
            (0x40e4, "SpriteRendererDataAccessExtensions", 0, "UnityEngine.U2D.SpriteRendererDataAccessExtensions"),
        ] {
            let ty = class - 0x1000;
            let mut c = MockClass {
                ptr: class, image: img_core, name, ns: "UnityEngine",
                parent: base, flags: 1, is_valuetype: false, ty,
                fields: vec![], methods: vec![],
            };
            if class == 0x40e4 {
                c.ns = "UnityEngine.U2D";
                c.methods = vec![
                    MockMethod {
                        ptr: 0x60e1, name: "SetBoneTransforms_Injected", flags: 0x11,
                        return_type: ty_void, params: vec![ty_intptr, ptr_void, ty_i32],
                    },
                    MockMethod {
                        ptr: 0x60e2, name: "SetBoneTransformsArray", flags: 0x11,
                        return_type: ty_void, params: vec![0x30e5, ptr_void, ptr_void, ptr_void, ty_i32],
                    },
                ];
            }
            st.types.insert(ty, MockType { kind: 0x12, byref: false, name: full, class });
            st.classes.insert(class, c);
        }
        st.types.insert(0x30e5, MockType { kind: 0x1d, byref: false, name: "UnityEngine.SpriteRenderer[]", class: 0x40e5 });
        // Sparse metadata harness for an out struct with an array of
        // string-bearing value records, including a null string element.
        let mut bone = st.classes[&cls_vec3].clone();
        bone.ptr=0x40f1;
        bone.ty=0x30f1;
        bone.name="HumanBone";
        bone.fields=vec![
            MockField { ptr:0x50f4,name:"m_BoneName",ty:ty_str,flags:6,offset:16 },
            MockField { ptr:0x50f5,name:"m_HumanName",ty:ty_str,flags:6,offset:24 },
        ];
        st.types.insert(bone.ty,MockType {kind:0x11,byref:false,name:"UnityEngine.HumanBone",class:bone.ptr});
        st.classes.insert(bone.ptr,bone);
        st.types.insert(0x30f2,MockType {kind:0x1d,byref:false,name:"UnityEngine.HumanBone[]",class:0x40f2});
        let mut desc=st.classes[&cls_vec3].clone();
        desc.ptr=0x40f3;
        desc.ty=0x30f3;
        desc.name="HumanDescription";
        desc.fields=vec![MockField {ptr:0x50f6,name:"human",ty:0x30f2,flags:6,offset:16}];
        st.types.insert(desc.ty,MockType {kind:0x11,byref:false,name:"UnityEngine.HumanDescription",class:desc.ptr});
        st.classes.insert(desc.ptr,desc);
        let mut group = st.classes[&cls_vec3].clone();
        group.ptr = 0x40a0;
        group.name = "RendererCollection";
        group.fields = vec![
            MockField { ptr: 0x50a0, name: "height", ty: ty_f32, flags: 6, offset: 24 },
            MockField { ptr: 0x50a1, name: "objects", ty: 0x30a1, flags: 6, offset: 16 },
        ];
        group.ty = 0x30a0;
        st.types.insert(group.ty, MockType { kind: 0x11, byref: false, name: "UnityEngine.RendererCollection", class: group.ptr });
        st.types.insert(0x30a1, MockType { kind: 0x1d, byref: false, name: "UnityEngine.GameObject[]", class: 0x40a1 });
        st.classes.insert(group.ptr, group);
        let mut buffer = st.classes[&cls_vec3].clone();
        buffer.ptr = 0x4097;
        buffer.name = "PlaneStorage";
        buffer.fields = vec![MockField { ptr: 0x5054, name: "FixedElementField", ty: ty_f32, flags: 6, offset: 16 }];
        buffer.ty = 0x3097;
        st.types.insert(buffer.ty, MockType { kind: 0x11, byref: false, name: "UnityEngine.PlaneStorage", class: buffer.ptr });
        st.classes.insert(buffer.ptr, buffer);
        // A closed generic parent is returned by class_get_parent, but
        // only the definition is present in the image enumeration.
        let mut inflated = st.classes[&cls_box].clone();
        inflated.ptr = 0x4099;
        st.classes.insert(inflated.ptr, inflated);
        let mut derived = st.classes[&cls_box].clone();
        derived.ptr = 0x4098;
        derived.parent = 0x4099;
        derived.name = "Derived";
        derived.fields = vec![
            MockField { ptr:0x5051, name:"count",ty:ty_i32,flags:6,offset:16 },
            MockField { ptr:0x5052, name:"caption",ty:ty_str,flags:1,offset:24 },
        ];
        derived.fields.push(MockField { ptr:0x5053,name:"strings",ty:0x3070,flags:6,offset:32 });
        // An inline Slot<GameObject> needs the closed value type, even
        // before the game has run its first field initializer.
        let mut slot = st.classes[&cls_vec3].clone();
        slot.image = img_game;
        slot.ptr = 0x4094;
        slot.ns = "Game";
        slot.name = "Slot`1";
        slot.ty = 0x3094;
        slot.fields = vec![MockField { ptr: 0x5057, name: "value", ty: 0x3093, flags: 6, offset: 16 }];
        st.types.insert(0x3093, MockType { kind: 0x13, byref: false, name: "T", class: 0 });
        st.types.insert(slot.ty, MockType { kind: 0x11, byref: false, name: "Game.Slot`1", class: slot.ptr });
        st.classes.insert(slot.ptr, slot.clone());
        slot.ptr = 0x4095;
        slot.ty = 0x3095;
        slot.fields.clear();
        st.types.insert(slot.ty, MockType { kind: 0x15, byref: false, name: "Game.Slot`1<UnityEngine.GameObject>", class: slot.ptr });
        st.classes.insert(slot.ptr, slot);
        derived.fields.push(MockField { ptr: 0x5058, name: "inline", ty: 0x3095, flags: 6, offset: 40 });
        st.classes.insert(derived.ptr, derived);
        // As well as Game.Boxed<T>, there is Game.Derived+Boxed<T>.
        // The closed parent of NestedChild has its own IL2CPP class address.
        let mut nested = st.classes[&cls_box].clone();
        nested.ptr = 0x40b1;
        nested.ns = "";
        nested.ty = 0x30b1;
        st.types.insert(nested.ty, MockType {kind:0x12,byref:false,name:"Game.Derived/Boxed`1",class:nested.ptr});
        st.classes.insert(nested.ptr,nested.clone());
        nested.ptr = 0x40b3;
        nested.ty = 0x30b3;
        st.types.insert(nested.ty, MockType {kind:0x15,byref:false,name:"Game.Derived/Boxed`1<UnityEngine.GameObject>",class:nested.ptr});
        st.classes.insert(nested.ptr,nested);
        let mut child = st.classes[&cls_box].clone();
        child.ptr = 0x40b2;
        child.ty = 0x30b2;
        child.parent = 0x40b3;
        child.name = "NestedChild";
        st.types.insert(child.ty, MockType {kind:0x12,byref:false,name:"Game.NestedChild",class:child.ptr});
        st.classes.insert(child.ptr,child);
        // The closed List and its element live outside the two reflected
        // Unity images, just like a collection from the player's core library.
        let mut list=st.classes[&cls_box].clone();
        list.image=0;
        list.ptr=0x4070;
        list.ty=0x3070;
        list.ns="System.Collections.Generic";
        list.name="List`1";
        list.fields=vec![
            MockField{ptr:0x5061,name:"_items",ty:0x3071,flags:1,offset:16},
            MockField{ptr:0x5062,name:"_size",ty:ty_i32,flags:1,offset:24},
            MockField{ptr:0x5063,name:"_version",ty:ty_i32,flags:1,offset:28},
        ];
        st.classes.insert(list.ptr,list);
        st.types.insert(0x3070,MockType{kind:0x15,byref:false,name:"System.Collections.Generic.List`1<System.String>",class:0x4070});
        st.types.insert(0x3071,MockType{kind:0x1d,byref:false,name:"System.String[]",class:0x4071});
        let mut string=st.classes[&cls_box].clone();
        string.image=0;
        string.ptr=0x4072;
        string.ns="System";
        string.name="String";
        string.ty=ty_str;
        st.classes.insert(string.ptr,string);
        (
            asm_list, cls_obj, cls_go, cls_comp, cls_behav, cls_mono, cls_tr, cls_vec3, cls_time,
            cls_script,
        )
    };
    let _ = (cls_obj, cls_comp, cls_behav, cls_mono, cls_tr, cls_vec3, cls_time, cls_script);

    // Register mock IL2CPP C-API exports on `Machine`.
    m.provide("il2cpp_set_data_dir", Arc::new(|_| Ok(Out::Ret(0))));
    m.provide("il2cpp_init", Arc::new(|_| Ok(Out::Ret(1))));
    m.provide("il2cpp_domain_get", Arc::new(|_| Ok(Out::Ret(0x9000))));
    m.provide(
        "il2cpp_domain_get_assemblies",
        Arc::new(move |m| {
            let out = m.arg(1)?;
            m.w64(out, 2)?;
            Ok(Out::Ret(asm_list))
        }),
    );
    {
        let st = state.clone();
        m.provide(
            "il2cpp_assembly_get_image",
            Arc::new(move |m| {
                let a = m.arg(0)?;
                let img = st
                    .lock()
                    .unwrap()
                    .images
                    .iter()
                    .find(|(_, ap, _)| *ap == a)
                    .map(|(_, _, ip)| *ip)
                    .unwrap_or(0);
                Ok(Out::Ret(img))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_image_get_name",
            Arc::new(move |m| {
                let img = m.arg(0)?;
                let mut st = st.lock().unwrap();
                let name = st
                    .images
                    .iter()
                    .find(|(_, _, ip)| *ip == img)
                    .map(|(n, _, _)| *n)
                    .unwrap_or("");
                Ok(Out::Ret(st.cstr(m, name)))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_image_get_class_count",
            Arc::new(move |m| {
                let img = m.arg(0)?;
                let n = st
                    .lock()
                    .unwrap()
                    .classes
                    .values()
                    .filter(|c| c.image == img && !matches!(c.ptr, 0x4099 | 0x4095 | 0x40b3))
                    .count();
                Ok(Out::Ret(n as u64))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_image_get_class",
            Arc::new(move |m| {
                let (img, idx) = (m.arg(0)?, m.arg(1)? as usize);
                let mut list: Vec<u64> = st
                    .lock()
                    .unwrap()
                    .classes
                    .values()
                    .filter(|c| c.image == img && !matches!(c.ptr, 0x4099 | 0x4095 | 0x40b3))
                    .map(|c| c.ptr)
                    .collect();
                list.sort_unstable();
                Ok(Out::Ret(list.get(idx).copied().unwrap_or(0)))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_class_from_name",
            Arc::new(move |m| {
                let (img, ns_ptr, name_ptr) = (m.arg(0)?, m.arg(1)?, m.arg(2)?);
                let (ns, name) = (m.cstr(ns_ptr)?, m.cstr(name_ptr)?);
                let found = st
                    .lock()
                    .unwrap()
                    .classes
                    .values()
                    .find(|c| c.image == img && !matches!(c.ptr, 0x4099 | 0x4095 | 0x40b3) && c.ns == ns && c.name == name)
                    .map(|c| c.ptr)
                    .unwrap_or(0);
                Ok(Out::Ret(found))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_class_get_name",
            Arc::new(move |m| {
                let c = m.arg(0)?;
                let mut st = st.lock().unwrap();
                let n = st.classes.get(&c).map(|c| c.name).unwrap_or("");
                Ok(Out::Ret(st.cstr(m, n)))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_class_get_namespace",
            Arc::new(move |m| {
                let c = m.arg(0)?;
                let mut st = st.lock().unwrap();
                let n = st.classes.get(&c).map(|c| c.ns).unwrap_or("");
                Ok(Out::Ret(st.cstr(m, n)))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_class_get_parent",
            Arc::new(move |m| {
                let c = m.arg(0)?;
                Ok(Out::Ret(
                    st.lock().unwrap().classes.get(&c).map(|c| c.parent).unwrap_or(0),
                ))
            }),
        );
    }
    m.provide("il2cpp_class_get_declaring_type", Arc::new(|m| {
        Ok(Out::Ret(if matches!(m.arg(0)?, 0x40b1 | 0x40b3) {0x4098} else {0}))
    }));
    {
        let st = state.clone();
        m.provide(
            "il2cpp_class_get_flags",
            Arc::new(move |m| {
                let c = m.arg(0)?;
                Ok(Out::Ret(
                    u64::from(st.lock().unwrap().classes.get(&c).map(|c| c.flags).unwrap_or(0)),
                ))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_class_is_valuetype",
            Arc::new(move |m| {
                let c = m.arg(0)?;
                Ok(Out::Ret(u64::from(
                    st.lock()
                        .unwrap()
                        .classes
                        .get(&c)
                        .is_some_and(|c| c.is_valuetype),
                )))
            }),
        );
    }
    m.provide("il2cpp_class_is_enum", Arc::new(|_| Ok(Out::Ret(0))));
    m.provide("il2cpp_class_is_interface", Arc::new(|_| Ok(Out::Ret(0))));
    m.provide("il2cpp_class_get_interfaces", Arc::new(|_| Ok(Out::Ret(0))));
    {
        let st = state.clone();
        m.provide(
            "il2cpp_class_get_fields",
            Arc::new(move |m| {
                let (c, cursor) = (m.arg(0)?, m.arg(1)?);
                let idx = m.r64(cursor)? as usize;
                let ptr = st
                    .lock()
                    .unwrap()
                    .classes
                    .get(&c)
                    .and_then(|c| c.fields.get(idx))
                    .map(|f| f.ptr)
                    .unwrap_or(0);
                if ptr != 0 {
                    m.w64(cursor, (idx + 1) as u64)?;
                }
                Ok(Out::Ret(ptr))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_field_get_name",
            Arc::new(move |m| {
                let fp = m.arg(0)?;
                let mut st = st.lock().unwrap();
                let n = st
                    .classes
                    .values()
                    .flat_map(|c| &c.fields)
                    .find(|f| f.ptr == fp)
                    .map(|f| f.name)
                    .unwrap_or("");
                Ok(Out::Ret(st.cstr(m, n)))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_field_get_type",
            Arc::new(move |m| {
                let fp = m.arg(0)?;
                let ty = st
                    .lock()
                    .unwrap()
                    .classes
                    .values()
                    .flat_map(|c| &c.fields)
                    .find(|f| f.ptr == fp)
                    .map(|f| f.ty)
                    .unwrap_or(0);
                Ok(Out::Ret(ty))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_field_get_flags",
            Arc::new(move |m| {
                let fp = m.arg(0)?;
                let flags = st
                    .lock()
                    .unwrap()
                    .classes
                    .values()
                    .flat_map(|c| &c.fields)
                    .find(|f| f.ptr == fp)
                    .map(|f| f.flags)
                    .unwrap_or(0);
                Ok(Out::Ret(u64::from(flags)))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_field_get_offset",
            Arc::new(move |m| {
                let fp = m.arg(0)?;
                let off = st
                    .lock()
                    .unwrap()
                    .classes
                    .values()
                    .flat_map(|c| &c.fields)
                    .find(|f| f.ptr == fp)
                    .map(|f| f.offset)
                    .unwrap_or(0);
                Ok(Out::Ret(u64::from(off)))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_class_get_field_from_name",
            Arc::new(move |m| {
                let (c, name_ptr) = (m.arg(0)?, m.arg(1)?);
                let name = m.cstr(name_ptr)?;
                let found = st
                    .lock()
                    .unwrap()
                    .classes
                    .get(&c)
                    .and_then(|c| c.fields.iter().find(|f| f.name == name))
                    .map(|f| f.ptr)
                    .unwrap_or(0);
                Ok(Out::Ret(found))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_class_get_methods",
            Arc::new(move |m| {
                let (c, cursor) = (m.arg(0)?, m.arg(1)?);
                let idx = m.r64(cursor)? as usize;
                let ptr = st
                    .lock()
                    .unwrap()
                    .classes
                    .get(&c)
                    .and_then(|c| c.methods.get(idx))
                    .map(|meth| meth.ptr)
                    .unwrap_or(0);
                if ptr != 0 {
                    m.w64(cursor, (idx + 1) as u64)?;
                }
                Ok(Out::Ret(ptr))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_method_get_name",
            Arc::new(move |m| {
                let mp = m.arg(0)?;
                let mut st = st.lock().unwrap();
                let n = st
                    .classes
                    .values()
                    .flat_map(|c| &c.methods)
                    .find(|meth| meth.ptr == mp)
                    .map(|meth| meth.name)
                    .unwrap_or("");
                Ok(Out::Ret(st.cstr(m, n)))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_method_get_flags",
            Arc::new(move |m| {
                let mp = m.arg(0)?;
                let f = st
                    .lock()
                    .unwrap()
                    .classes
                    .values()
                    .flat_map(|c| &c.methods)
                    .find(|meth| meth.ptr == mp)
                    .map(|meth| meth.flags)
                    .unwrap_or(0);
                Ok(Out::Ret(u64::from(f)))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_method_get_param_count",
            Arc::new(move |m| {
                let mp = m.arg(0)?;
                let n = st
                    .lock()
                    .unwrap()
                    .classes
                    .values()
                    .flat_map(|c| &c.methods)
                    .find(|meth| meth.ptr == mp)
                    .map(|meth| meth.params.len())
                    .unwrap_or(0);
                Ok(Out::Ret(n as u64))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_method_get_param",
            Arc::new(move |m| {
                let (mp, idx) = (m.arg(0)?, m.arg(1)? as usize);
                let p = st
                    .lock()
                    .unwrap()
                    .classes
                    .values()
                    .flat_map(|c| &c.methods)
                    .find(|meth| meth.ptr == mp)
                    .and_then(|meth| meth.params.get(idx).copied())
                    .unwrap_or(0);
                Ok(Out::Ret(p))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_method_get_return_type",
            Arc::new(move |m| {
                let mp = m.arg(0)?;
                let r = st
                    .lock()
                    .unwrap()
                    .classes
                    .values()
                    .flat_map(|c| &c.methods)
                    .find(|meth| meth.ptr == mp)
                    .map(|meth| meth.return_type)
                    .unwrap_or(0);
                Ok(Out::Ret(r))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_class_get_method_from_name",
            Arc::new(move |m| {
                let (c, name_ptr, arity) = (m.arg(0)?, m.arg(1)?, m.arg(2)? as usize);
                let name = m.cstr(name_ptr)?;
                if c == 0x9010 && name == "GetGenericArguments" && arity == 0 {
                    return Ok(Out::Ret(0x9011));
                }
                let found = st
                    .lock()
                    .unwrap()
                    .classes
                    .get(&c)
                    .and_then(|c| {
                        c.methods
                            .iter()
                            .find(|meth| meth.name == name && meth.params.len() == arity)
                    })
                    .map(|meth| meth.ptr)
                    .unwrap_or(0);
                Ok(Out::Ret(found))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_type_get_name",
            Arc::new(move |m| {
                let tp = m.arg(0)?;
                let name = st
                    .lock()
                    .unwrap()
                    .types
                    .get(&tp)
                    .map(|t| t.name)
                    .unwrap_or("");
                Ok(Out::Ret(m.new_cstr(name)?))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_type_get_type",
            Arc::new(move |m| {
                let tp = m.arg(0)?;
                Ok(Out::Ret(u64::from(
                    st.lock().unwrap().types.get(&tp).map(|t| t.kind).unwrap_or(0),
                )))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_type_is_byref",
            Arc::new(move |m| {
                let tp = m.arg(0)?;
                Ok(Out::Ret(u64::from(
                    st.lock()
                        .unwrap()
                        .types
                        .get(&tp)
                        .is_some_and(|t| t.byref),
                )))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_class_from_type",
            Arc::new(move |m| {
                let tp = m.arg(0)?;
                Ok(Out::Ret(
                    st.lock().unwrap().types.get(&tp).map(|t| t.class).unwrap_or(0),
                ))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_class_get_type",
            Arc::new(move |m| {
                let c = m.arg(0)?;
                Ok(Out::Ret(
                    st.lock().unwrap().classes.get(&c).map(|c| c.ty).unwrap_or(0),
                ))
            }),
        );
    }
    m.provide("il2cpp_class_value_size", Arc::new(|m| {
        let out = m.arg(1)?;
        m.w32(out, 8)?;
        Ok(Out::Ret(match m.arg(0)? { 0x4007 => 12, 0x400d => 8, 0x4097 => 160, 0x4096 | 0x40a0 | 0x40f1 => 16, 0x40f0 | 0x40f5 => 32, 0x40f3 => 8, _ => 0 }))
    }));
    for (name, text) in [
        ("il2cpp_format_exception", "Game.TestException: engine failure"),
        ("il2cpp_format_stack_trace", "  at Game.Run()"),
    ] {
        m.provide(name, Arc::new(move |m| {
            let buffer = m.arg(1)?;
            assert!(m.arg(2)? > text.len() as u64);
            m.write(buffer, text.as_bytes())?;
            m.write(buffer + text.len() as u64, &[0])?;
            Ok(Out::Ret(0))
        }));
    }
    m.provide("il2cpp_object_unbox", Arc::new(|m| Ok(Out::Ret(m.arg(0)? + 16))));
    m.provide("il2cpp_object_header_size", Arc::new(|_| Ok(Out::Ret(16))));
    {
        let st = state.clone();
        m.provide(
            "il2cpp_object_new",
            Arc::new(move |m| {
                let class = m.arg(0)?;
                let obj = m.alloc(64)?;
                st.lock().unwrap().objects.insert(obj, class);
                Ok(Out::Ret(obj))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_object_get_class",
            Arc::new(move |m| {
                let obj = m.arg(0)?;
                Ok(Out::Ret(
                    st.lock().unwrap().objects.get(&obj).copied().unwrap_or(0),
                ))
            }),
        );
    }
    m.provide(
        "il2cpp_object_get_virtual_method",
        Arc::new(|m| Ok(Out::Ret(m.arg(1)?))),
    );
    {
        let st = state.clone();
        m.provide(
            "il2cpp_gchandle_new",
            Arc::new(move |m| {
                let obj = m.arg(0)?;
                let mut st = st.lock().unwrap();
                let h = st.next_handle;
                st.next_handle += 1;
                st.handles.insert(h, obj);
                Ok(Out::Ret(h))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_gchandle_get_target",
            Arc::new(move |m| {
                let h = m.arg(0)?;
                Ok(Out::Ret(
                    st.lock().unwrap().handles.get(&h).copied().unwrap_or(0),
                ))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_gchandle_free",
            Arc::new(move |m| {
                let h = m.arg(0)?;
                st.lock().unwrap().handles.remove(&h);
                Ok(Out::Ret(0))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_string_new_utf16",
            Arc::new(move |m| {
                let (units_ptr, len) = (m.arg(0)?, m.arg(1)? as usize);
                let raw = m.read(units_ptr, len * 2)?;
                let units: Vec<u16> = raw
                    .chunks_exact(2)
                    .map(|b| u16::from_le_bytes([b[0], b[1]]))
                    .collect();
                let s_obj = m.alloc(32 + len as u64 * 2)?;
                m.write(s_obj + 20, &raw)?;
                st.lock().unwrap().strings.insert(s_obj, units);
                Ok(Out::Ret(s_obj))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_string_length",
            Arc::new(move |m| {
                let s = m.arg(0)?;
                Ok(Out::Ret(
                    st.lock()
                        .unwrap()
                        .strings
                        .get(&s)
                        .map(|v| v.len() as u64)
                        .unwrap_or(0),
                ))
            }),
        );
    }
    m.provide(
        "il2cpp_string_chars",
        Arc::new(|m| Ok(Out::Ret(m.arg(0)? + 20))),
    );
    {
        let st = state.clone();
        m.provide(
            "il2cpp_add_internal_call",
            Arc::new(move |m| {
                let name_ptr = m.arg(0)?;
                let name = m.cstr(name_ptr)?;
                let stub = m.arg(1)?;
                st.lock().unwrap().icalls.insert(name, stub);
                Ok(Out::Ret(0))
            }),
        );
    }
    {
        let st = state.clone();
        m.provide(
            "il2cpp_resolve_icall",
            Arc::new(move |m| {
                let name_ptr = m.arg(0)?;
                let name = m.cstr(name_ptr)?;
                Ok(Out::Ret(
                    st.lock().unwrap().icalls.get(&name).copied().unwrap_or(0),
                ))
            }),
        );
    }
    m.provide("il2cpp_get_corlib", Arc::new(|_| Ok(Out::Ret(0x2001))));
    {
        let st = state.clone();
        m.provide(
            "il2cpp_class_get_image",
            Arc::new(move |m| {
                let c = m.arg(0)?;
                Ok(Out::Ret(
                    st.lock().unwrap().classes.get(&c).map(|c| c.image).unwrap_or(0),
                ))
            }),
        );
    }
    let raised_msg = Arc::new(Mutex::new(String::new()));
    {
        let raised_msg = raised_msg.clone();
        m.provide(
            "il2cpp_exception_from_name_msg",
            Arc::new(move |m| {
                let (ns_ptr, name_ptr, msg_ptr) = (m.arg(1)?, m.arg(2)?, m.arg(3)?);
                let (ns, name, msg) = (m.cstr(ns_ptr)?, m.cstr(name_ptr)?, m.cstr(msg_ptr)?);
                *raised_msg.lock().unwrap() = format!("{ns}.{name}: {msg}");
                Ok(Out::Ret(0xdead_beef))
            }),
        );
    }
    // Real guest code for `il2cpp_raise_exception(exc)`: stores RCX at
    // `[scratch + 0x60]` and returns to Awake (proving tail-call preserved the
    // return address and passed `exc` in RCX).
    let raise_code_at = m.region(0x1000).unwrap();
    let mut raise_code = vec![0x48, 0xb8]; // mov rax, scratch + 0x60
    raise_code.extend((scratch + 0x60).to_le_bytes());
    raise_code.extend([0x48, 0x89, 0x08, 0xc3]); // mov [rax], rcx; ret
    m.write(raise_code_at, &raise_code).unwrap();
    m.executable(raise_code_at, 0x1000).unwrap();
    m.exports.insert("il2cpp_raise_exception".into(), raise_code_at);

    m.provide(
        "il2cpp_free",
        Arc::new(|m| {
            let ptr = m.arg(0)?;
            m.dealloc(ptr);
            Ok(Out::Ret(0))
        }),
    );

    // Replace `il2cpp_runtime_invoke` export with a real x86-64 trampoline
    // that jumps directly to `awake_code_at` (so `drive_guest_call` runs guest
    // x64 JIT code and intercepts all Unity icall stubs cleanly!).
    let invoke_trampoline = m.region(0x1000).unwrap();
    // il2cpp_runtime_invoke(method, obj, params, exc):
    //   mov qword ptr [r9], 0
    //   mov rcx, rdx          ; this
    //   mov rax, awake_code_at
    //   jmp rax
    let mut tramp = vec![
        0x49, 0xc7, 0x01, 0, 0, 0, 0, // mov qword ptr [r9], 0
        0x48, 0x89, 0xd1, // mov rcx, rdx
        0x48, 0xb8, // mov rax, imm64
    ];
    tramp.extend(awake_code_at.to_le_bytes());
    tramp.extend([0xff, 0xe0]); // jmp rax
    m.write(invoke_trampoline, &tramp).unwrap();
    m.executable(invoke_trampoline, 0x1000).unwrap();
    m.exports
        .insert("il2cpp_runtime_invoke".into(), invoke_trampoline);

    // 1. Boot Il2Cpp runtime in guest x64 JIT.
    let guest = Arc::new(Il2Cpp::start(&mut m, "Test_Data").unwrap());

    // Model the reflection-only System.Type[] for Boxed<GameObject>.
    // No offsets into a particular release's Il2CppGenericClass are supplied.
    let args = m.alloc(40).unwrap();
    m.w64(args + 32, 0x9013).unwrap();
    state.lock().unwrap().objects.insert(0x9012, 0x9010);
    state.lock().unwrap().objects.insert(args, 0x9014);
    for (name, result) in [
        ("il2cpp_class_is_inflated", 1), ("il2cpp_type_get_object", 0x9012),
        ("il2cpp_class_from_system_type", cls_go),
        ("il2cpp_array_object_header_size", 32), ("il2cpp_array_length", 1),
    ] {
        let ptr = m.provide(name, Arc::new(move |_| Ok(Out::Ret(result))));
        m.exports.insert(name.to_owned(), ptr);
    }
    let stride=m.provide("il2cpp_array_element_size",Arc::new(|m| Ok(Out::Ret(if m.arg(0)?==0x40f2 {16} else {8}))));
    m.exports.insert("il2cpp_array_element_size".into(),stride);
    let array_element=m.provide("il2cpp_class_get_element_class",Arc::new(move |m| {
        if m.arg(0)? == 0x40f2 {return Ok(Out::Ret(0x40f1));}
        if m.arg(0)? == 0x40e5 {return Ok(Out::Ret(0x40e1));}
        if m.arg(0)? == 0x9014 {return Ok(Out::Ret(0x9010));}
        if m.arg(0)? == 0x40a1 {return Ok(Out::Ret(cls_go));}
        assert_eq!(m.arg(0)?,0x4071);
        Ok(Out::Ret(0x4072))
    }));
    m.exports.insert("il2cpp_class_get_element_class".into(),array_element);
    let st=state.clone();
    let new_array=m.provide("il2cpp_array_new",Arc::new(move |m| {
        let component = m.arg(0)?;
        let (class,stride)=match component {
            0x4072 => (0x4071,8),
            0x40f1 => (0x40f2,16),
            0x40e1 => (0x40e5,8),
            x if x==cls_go => (0x40a1,8),
            _ => panic!("unknown test element class"),
        };
        let len=m.arg(1)?;
        let ptr=m.alloc(32+len*stride)?;
        st.lock().unwrap().objects.insert(ptr,class);
        m.w64(ptr+24,len)?;
        m.w64(ptr+8,component)?;
        Ok(Out::Ret(ptr))
    }));
    m.exports.insert("il2cpp_array_new".into(),new_array);
    let reflection = m.provide("reflect_generic_arguments", Arc::new(move |m| {
        assert_eq!(m.arg(0)?, 0x9011);
        assert_eq!(m.arg(1)?, 0x9012);
        Ok(Out::Ret(args))
    }));
    m.exports.insert("il2cpp_runtime_invoke".into(), reflection);

    // 2. Populate metadata-only CLR assemblies from Il2Cpp reflection.
    let mut vm = Runtime::with_game_config(RuntimeConfig::default());
    let map = metadata::populate(&mut m, &guest, &mut vm).unwrap();
    let actual = map.type_for_class(&mut vm, &guest, &mut m, 0x40b3).unwrap().unwrap();
    assert_eq!(&actual.generic_args[..], &[map.class_to_type[&cls_go].clone()]);
    assert_eq!(actual.token, map.class_to_type[&0x40b1].token);
    assert_eq!(map.class_for_type(&vm,&guest,&mut m,&actual).unwrap(), Some(0x40b3));
    vm.new_object(&actual).unwrap();
    m.exports.insert("il2cpp_runtime_invoke".into(), invoke_trampoline);
    assert!(state.lock().unwrap().handles.is_empty());
    assert_eq!(map.assembly_count, 2);
    assert_eq!(map.type_count, 30); // Includes the four sprite fixture classes.

    // Verify GenericParam row was emitted for `Game.Boxed`1`.
    let game_asm_id = vm
        .assemblies()
        .find(|(_, a)| a.name == "Assembly-CSharp")
        .map(|(id, _)| id)
        .unwrap();
    {
        use crysirror_dotnet::clr::metadata::TypeSig;
        let method = vm.find_method(game_asm_id, "TestScript", "PointerSignature", 2).unwrap();
        let sig = &vm.assembly(game_asm_id).unwrap().method(method.token).unwrap().signature;
        let ptr = TypeSig::Ptr(Box::new(TypeSig::I4));
        assert_eq!(sig.return_type, ptr);
        assert_eq!(sig.params, [
            TypeSig::ByRef(Box::new(TypeSig::Ptr(Box::new(ptr)))),
            TypeSig::Ptr(Box::new(TypeSig::Void)),
        ]);
    }
    let box_ty = vm.find_type(game_asm_id, "Game.Boxed`1").unwrap();
    let derived = vm.find_type(game_asm_id, "Game.Derived").unwrap();
    let mut closed = box_ty.clone();
    closed.generic_args = vec![map.class_to_type[&cls_go].clone()].into();
    assert!(vm.type_assignable(&derived, &closed).unwrap());
    let child = vm.find_type(game_asm_id, "Game.NestedChild").unwrap();
    let mut nested = vm.find_type(game_asm_id, "Game.Derived+Boxed`1").unwrap();
    nested.generic_args = closed.generic_args.clone();
    assert!(vm.type_assignable(&child, &nested).unwrap());
    assert!(!vm.type_assignable(&child, &closed).unwrap());
    let derived_object = vm.new_object(&derived).unwrap();
    let Value::Struct(inline) = vm.get_field(derived_object, "inline").unwrap() else { panic!("lost generic struct") };
    assert_eq!(&inline.ty.generic_args[..], &[map.class_to_type[&cls_go].clone()]);
    assert!(inline.fields.values().any(Value::is_null));
    assert!(vm.new_object(&box_ty).is_err());
    closed.generic_args = vec![vm.builtin("System.Int32")].into();
    assert!(!vm.type_assignable(&derived, &closed).unwrap());
    assert!(!vm.type_assignable(&box_ty, &derived).unwrap());
    assert_eq!(
        vm.assembly(game_asm_id)
            .unwrap()
            .generic_params
            .iter()
            .filter(|gp| gp.owner == box_ty.token)
            .count(),
        1
    );

    // Verify UnityEngine.Vector3 layout synthesized from IL2CPP metadata.
    let vec3_ty = vm
        .assemblies()
        .find_map(|(id, _)| vm.find_type(id, "UnityEngine.Vector3").ok())
        .expect("UnityEngine.Vector3");
    assert_eq!(vm.unmanaged_size(&vec3_ty).unwrap(), Some(12));
    let buffer = vm.find_type(vec3_ty.assembly, "UnityEngine.PlaneStorage").unwrap();
    assert_eq!(vm.unmanaged_size(&buffer).unwrap(), Some(160));
    let mut image = vec![0; 160];
    image[156..].copy_from_slice(&(-22.5f32).to_le_bytes());
    let value = vm.native_value_from_image(&buffer, &image).unwrap();
    assert_eq!(vm.native_value_image(&buffer, &value).unwrap(), image);
    // Warm layout reuse must not alias the buffer or retain a previous call's
    // image. Interleave another type, malformed lengths and a reference type.
    let mut next = image.clone();
    next[156..].copy_from_slice(&3.5f32.to_le_bytes());
    let later = vm.native_value_from_image(&buffer, &next).unwrap();
    let xyz = [1.25f32, -0., -8.5].map(f32::to_ne_bytes).concat();
    let vec = vm.native_value_from_image(&vec3_ty, &xyz).unwrap();
    assert!(vm.native_value_from_image(&buffer, &next[..159]).is_err());
    assert!(vm.native_value_from_image(&vec3_ty, &next).is_err());
    assert!(vm.native_value_from_image(&map.class_to_type[&cls_go], &xyz).is_err());
    assert_eq!(vm.native_value_image(&vec3_ty, &vec).unwrap(), xyz);
    assert_eq!(vm.native_value_image(&buffer, &later).unwrap(), next);
    assert_eq!(vm.native_value_image(&buffer, &value).unwrap(), image);

    // Array arguments remain writable across an engine callback. Preserve
    // signed zero and NaN payloads, including in a rectangular value array.
    let second = [0x7fc0_1234_u32, 0x8000_0000, 9].map(u32::to_ne_bytes).concat();
    let raw = [xyz.clone(), second.clone()].concat();
    let id = vm.array_from_native_image(&vec3_ty, &[2, 1], raw.clone()).unwrap();
    let array = Value::Object(id);
    let (dims, bytes) = vm.native_array_image(&array, &vec3_ty).unwrap();
    assert_eq!(dims, [2, 1]);
    assert!(matches!(bytes, std::borrow::Cow::Borrowed(_)));
    assert_eq!(&*bytes, raw);
    let crysirror_dotnet::clr::value::ObjectData::Array { elements, .. } =
        vm.heap.get_mut(id).unwrap() else { unreachable!() };
    elements.set(1, vec.clone()).unwrap();
    assert_eq!(&*vm.native_array_image(&array, &vec3_ty).unwrap().1, xyz.repeat(2));
    assert!(vm.native_array_image(&array, &buffer).is_err());
    let empty = vm.array_from_native_image(&vec3_ty, &[0], Vec::new()).unwrap();
    assert!(vm.native_array_image(&Value::Object(empty), &vec3_ty).unwrap().1.is_empty());
    let both = [image.clone(), next.clone()].concat();
    let fixed = vm.array_from_native_image(&buffer, &[2], both.clone()).unwrap();
    assert_eq!(&*vm.native_array_image(&Value::Object(fixed), &buffer).unwrap().1, both);
    for bad in [&[][..], &[usize::MAX, 2], &[1], &[3]] {
        assert!(vm.array_from_native_image(&vec3_ty, bad, raw.clone()).is_err());
    }
    assert!(vm.array_from_native_image(&map.class_to_type[&cls_go], &[0], vec![]).is_err());

    // 3. Create CrySirror's real Unity Engine & install all Unity internal calls.
    let engine = empty_engine("2020.3.33f1", [1280, 720]);
    {
        let mut clock = engine.clock.lock().unwrap();
        clock.time = 12.5;
    }
    let scene = engine.world().unwrap().new_scene("Init", "Assets/Init.unity", 0);
    engine.world().unwrap().active_scene = scene;
    crate::native::bind::install(&mut vm, &engine);
    // Register custom CLR host bindings to test >8B sret struct returns,
    // overloaded same-arity internal calls, and managed exception propagation.
    let vec3_for_cb = vec3_ty.clone();
    vm.bind(
        MethodKey {
            type_name: "UnityEngine.TestOps".into(),
            name: "MakeVec".into(),
            parameter_types: vec![
                "System.Single".into(),
                "System.Single".into(),
                "System.Single".into(),
            ],
            is_static: true,
        },
        move |vm, args| {
            let x = args[0].as_f32()?;
            let y = args[1].as_f32()?;
            let z = args[2].as_f32()?;
            let mut bytes = [0u8; 12];
            bytes[0..4].copy_from_slice(&(x * 2.0).to_le_bytes());
            bytes[4..8].copy_from_slice(&(y * 2.0).to_le_bytes());
            bytes[8..12].copy_from_slice(&(z * 2.0).to_le_bytes());
            Ok(Some(vm.native_value_from_image(&vec3_for_cb, &bytes)?))
        },
    );
    vm.bind(
        MethodKey {
            type_name: "UnityEngine.TestOps".into(),
            name: "Overload".into(),
            parameter_types: vec!["System.Int32".into()],
            is_static: true,
        },
        |_, args| Ok(Some(Value::I32(args[0].as_i32()? * 2))),
    );
    vm.bind(
        MethodKey {
            type_name: "UnityEngine.TestOps".into(),
            name: "Overload".into(),
            parameter_types: vec!["System.String".into()],
            is_static: true,
        },
        |vm, args| Ok(Some(Value::I32(vm.string_value(&args[0])?.len() as i32))),
    );
    vm.bind(
        MethodKey {
            type_name: "UnityEngine.TestOps".into(),
            name: "Fail".into(),
            parameter_types: vec![],
            is_static: true,
        },
        |_, _| {
            Err(crysirror_dotnet::clr::Error::Managed {
                type_name: "System.InvalidOperationException".into(),
                message: "boom".into(),
                stack_trace: Vec::new(),
            })
        },
    );
    let span_ty = vm
        .assemblies()
        .find_map(|(id, _)| vm.find_type(id, "UnityEngine.Bindings.ManagedSpanWrapper").ok())
        .expect("ManagedSpanWrapper");
    vm.bind(
        MethodKey {
            type_name: "UnityEngine.TestOps".into(),
            name: "EchoSpan".into(),
            parameter_types: vec![
                "UnityEngine.Bindings.ManagedSpanWrapper&".into(),
                "UnityEngine.Bindings.ManagedSpanWrapper&".into(),
            ],
            is_static: true,
        },
        move |vm, args| {
            let input = crate::native::math::deref(vm, &args[0])?;
            let in_bytes = vm.native_value_image(&span_ty, &input)?;
            let in_ptr = u64::from_le_bytes(in_bytes[0..8].try_into().unwrap()) as usize;
            let in_len = i32::from_le_bytes(in_bytes[8..12].try_into().unwrap()) as usize;
            let raw = vm.read_native(in_ptr, in_len * 2)?;
            let text = String::from_utf16_lossy(
                &raw.chunks_exact(2)
                    .map(|b| u16::from_le_bytes([b[0], b[1]]))
                    .collect::<Vec<_>>(),
            );
            let reply = format!("{text}!");
            let out_bytes: Vec<u8> = reply.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let out_ptr = vm.allocate_domain_storage(out_bytes.len(), 16)?;
            vm.write_native(out_ptr, &out_bytes)?;
            let mut img = vec![0u8; vm.unmanaged_size(&span_ty)?.unwrap_or(16)];
            img[0..8].copy_from_slice(&(out_ptr as u64).to_le_bytes());
            img[8..12].copy_from_slice(&(reply.encode_utf16().count() as i32).to_le_bytes());
            let out_val = vm.native_value_from_image(&span_ty, &img)?;
            crate::native::math::put(vm, &args[1], out_val)?;
            Ok(None)
        },
    );

    // Prepare a fresh guest GameObject wrapper and "Hero" string for Awake() to use.
    let fresh_go = guest.new_object(&mut m, cls_go).unwrap();
    let hero_str = guest.new_string(&mut m, "Hero").unwrap();
    m.w64(scratch + 0x28, fresh_go).unwrap();
    m.w64(scratch + 0x30, hero_str).unwrap();

    // 4. Construct GuestBridge and verify every engine call connected!
    let iter = m.names.iter().position(|s| s == "il2cpp_class_get_methods").unwrap();
    let enumerations = m.calls[iter];
    assert!(enumerations > 0 && !map.link_methods.is_empty());
    let (bridge, coverage) = GuestBridge::new(m, guest.clone(), engine.clone(), map, &mut vm, &pe).unwrap();
    assert_eq!(bridge.machine.borrow().calls[iter], enumerations, "linking enumerated classes again");
    assert!(bridge.metadata.link_methods.is_empty(), "transient reflection table retained");
    assert_eq!(coverage.connected, icall_sigs.len(), "unbound={:?} unconverted={:?}", coverage.unbound, coverage.unconverted);
    assert!(coverage.unbound.is_empty());
    assert!(coverage.unconverted.is_empty());
    bridge.verify_reference_identity(&mut vm, 0x4098);
    bridge.verify_message_argument(&mut vm, cls_vec3);
    bridge.verify_boxed_return(&mut vm, 0x400d, fresh_go);
    {
        let mut m = bridge.machine.borrow_mut();
        let error = guest.new_object(&mut m, 0x4098).unwrap();
        m.set(10, error);
    }
    bridge.log_exception().unwrap();
    assert!(bridge.engine.log.lock().unwrap().iter().any(|line|
        line.contains("Game.TestException: engine failure\n  at Game.Run()")));
    bridge.machine.borrow_mut().set(10, 0);
    assert!(bridge.log_exception().is_err());
    bridge.verify_operation_yield(&mut vm);
    bridge.verify_json_overwrite(cls_vec3);
    {
        let mut m = bridge.machine.borrow_mut();
        let definition = bridge.metadata.type_to_class[&box_ty];
        let mut mock = state.lock().unwrap();
        let mut candidate = mock.classes[&cls_go].methods[1].clone();
        candidate.ptr = 0x9101;
        let methods = &mut mock.classes.get_mut(&0x4099).unwrap().methods;
        methods.push(candidate.clone());
        candidate.ptr = 0x9102;
        methods.push(candidate);
        drop(mock);
        let class_token = m.provide("il2cpp_class_get_type_token", Arc::new(move |m| {
            let c = m.arg(0)?;
            Ok(Out::Ret(if c == definition || c == 0x4099 { 0x02000001 } else { 0x02000002 }))
        }));
        m.exports.insert("il2cpp_class_get_type_token".into(), class_token);
        let method_token = m.provide("il2cpp_method_get_token", Arc::new(move |m| {
            Ok(Out::Ret(0x06000000 | (m.arg(0)? & 0xff)))
        }));
        m.exports.insert("il2cpp_method_get_token".into(), method_token);
        let receiver = guest.new_object(&mut m, 0x4098).unwrap();
        // The second candidate has the same name and arity as the first.
        assert_eq!(guest.instance_method(&mut m, receiver, definition, 0x9202).unwrap(), 0x9102);
        assert!(guest.instance_method(&mut m, receiver, definition, 0x9203).is_err());
        assert_eq!(guest.instance_method(&mut m, receiver, 0x4098, 0x9201).unwrap(), 0x9201);
    }
    {
        let ty = vm.find_type(game_asm_id, "Game.NativeResource").unwrap();
        let object = vm.new_object(&ty).unwrap();
        let raw = guest.new_object(&mut bridge.machine.borrow_mut(), 0x4092).unwrap();
        bridge.machine.borrow_mut().w64(raw + 32, 719).unwrap();
        bridge.sync_native_constructor(&mut vm, object, raw, "m_Ptr").unwrap();
        assert_eq!(vm.get_field(object, "m_Ptr").unwrap(), Value::NativeInt(719));
        assert_eq!(bridge.receiver_to_guest(&mut vm, &Value::Object(object)).unwrap(), raw);
    }
    bridge.verify_array_shapes(&mut vm);
    bridge.verify_list_writes(&mut vm, args);
    {
        let mut m=bridge.machine.borrow_mut();
        let barrier=m.provide("il2cpp_gc_wbarrier_set_field",Arc::new(|m| {
            let slot=m.arg(1)?;
            let raw=m.arg(2)?;
            m.w64(slot,raw)?;
            Ok(Out::Ret(0))
        }));
        m.exports.insert("il2cpp_gc_wbarrier_set_field".into(),barrier);
    }
    {
        let _guard=ActiveGuard::enter(&bridge);
        bridge.verify_keyword_layout(&mut vm);
        bridge.verify_embedded_keyword(&mut vm).unwrap();
        bridge.verify_font_output(&mut vm);
        bridge.verify_native_arrays(args);
        bridge.verify_producer(args).unwrap();
        bridge.verify_covariant_array(&mut vm, cls_go, cls_obj).unwrap();
        bridge.verify_restore_without_callback(&mut vm,&derived);
        bridge.verify_class_fields(&mut vm, &derived).unwrap();
        crate::native::bind::web::buffers::verify_buffers(&engine, &mut vm).unwrap();
        crate::native::bind::srp::memory::verify_guest_rows(&engine, &mut vm).unwrap();
    }

    // Fill the guest icall table with the registered stub addresses!
    {
        let mut m = bridge.machine.borrow_mut();
        for (i, sig) in icall_sigs.iter().enumerate() {
            let stub = guest.resolve_icall(&mut m, sig).unwrap();
            assert_ne!(stub, 0, "missing stub for {sig}");
            m.w64(icall_table + 8 * i as u64, stub).unwrap();
        }
    }

    // 5. Install CLR external-method fallback and invoke TestScript::Awake from CLR!
    GuestBridge::install_clr_fallback(&mut vm);
    let script_asm = vm
        .assemblies()
        .find(|(_, a)| a.name == "Assembly-CSharp")
        .map(|(id, _)| id)
        .unwrap();
    let script_ty = vm.find_type(script_asm, "TestScript").unwrap();
    let script_obj = vm.new_object(&script_ty).unwrap();
    let awake_method = vm.find_method(script_asm, "TestScript", "Awake", 0).unwrap();

    {
        let _guard = ActiveGuard::enter(&bridge);
        vm.invoke(awake_method, &[Value::Object(script_obj)]).unwrap();
    }

    // 6. Verify every bidirectional side effect!
    let (got_time, got_pos, got_name, sret_vec, ov_int, ov_str, raised_ptr) = {
        let mut m = bridge.machine.borrow_mut();
        let time = f32::from_bits(m.r32(scratch).unwrap());
        let x = f32::from_bits(m.r32(scratch + 0x04).unwrap());
        let y = f32::from_bits(m.r32(scratch + 0x08).unwrap());
        let z = f32::from_bits(m.r32(scratch + 0x0c).unwrap());
        let name_ptr = m.r64(scratch + 0x20).unwrap();
        let name = guest.string(&mut m, name_ptr).unwrap();
        let sx = f32::from_bits(m.r32(scratch + 0x40).unwrap());
        let sy = f32::from_bits(m.r32(scratch + 0x44).unwrap());
        let sz = f32::from_bits(m.r32(scratch + 0x48).unwrap());
        let ov_int = m.r32(scratch + 0x50).unwrap() as i32;
        let ov_str = m.r32(scratch + 0x58).unwrap() as i32;
        let raised_ptr = m.r64(scratch + 0x60).unwrap();
        (
            time,
            Vec3::new(x, y, z),
            name,
            Vec3::new(sx, sy, sz),
            ov_int,
            ov_str,
            raised_ptr,
        )
    };
    assert_eq!(got_time, 12.5);
    assert_eq!(got_pos, Vec3::new(1.5, 2.5, -3.25));
    assert_eq!(got_name, "Hero");
    assert_eq!(sret_vec, Vec3::new(3.0, 5.0, -6.5));
    assert_eq!(ov_int, 42);
    assert_eq!(ov_str, 4);
    assert_eq!(raised_ptr, 0xdead_beef);
    assert_eq!(
        *raised_msg.lock().unwrap(),
        "System.InvalidOperationException: boom"
    );

    // Verify ManagedSpanWrapper& UTF-16 input + output round-trip across JIT!
    let echoed = {
        let mut m = bridge.machine.borrow_mut();
        let out_ptr = m.r64(scratch + 0x80).unwrap();
        let out_len = m.r32(scratch + 0x88).unwrap() as usize;
        assert_ne!(out_ptr, 0);
        assert_eq!(out_len, 7);
        let raw = m.read(out_ptr, out_len * 2).unwrap();
        let units: Vec<u16> = raw
            .chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    };
    assert_eq!(echoed, "Hi6000!");

    // Verify CrySirror's Unity World holds the live GameObject and Transform!
    let world = engine.world().unwrap();
    let go_id = {
        let mut m = bridge.machine.borrow_mut();
        let native = m.r64(fresh_go + 16).unwrap();
        m.r32(native + 8).unwrap() as i32
    };
    assert_ne!(go_id, 0);
    assert_eq!(world.obj(go_id).unwrap().name, "Hero");
    let tr_id = world.transform_of(go_id).unwrap();
    assert_eq!(world.tr(tr_id).unwrap().position, Vec3::new(1.5, 2.5, -3.25));
    let go = world.wrapper(go_id).unwrap();
    let transform = world.wrapper(tr_id).unwrap();
    drop(world);
    {
        let _guard = ActiveGuard::enter(&bridge);
        verify_sprite_skin(&bridge, &mut vm, go_id, icall_table);
    }
    let request = Value::Object(vm.type_object(&bridge.metadata.class_to_type[&cls_tr]).unwrap());
    let found = crate::native::bind::core::fast_component(&engine, &mut vm, &go, &request).unwrap();
    assert_eq!(found, transform);
    let mut m = bridge.machine.borrow_mut();
    let next = m.reg(4) - 64;
    m.w64(next, 0x4242).unwrap();
    bridge.write_component_slot(&mut m, &mut vm, next, &found).unwrap();
    let pointer = m.r64(next - 8).unwrap();
    let native = m.r64(pointer + 16).unwrap();
    assert_eq!(m.r32(native + 8).unwrap() as i32, tr_id);
    bridge.write_component_slot(&mut m, &mut vm, next, &Value::Null).unwrap();
    assert_eq!(m.r64(next - 8).unwrap(), 0);
    assert_eq!(m.r64(next).unwrap(), 0x4242);
    assert!(bridge.write_component_slot(&mut m, &mut vm, scratch, &found).is_err());
    bridge.check_owner_view(&mut m, &mut vm, fresh_go, &go);
    // Exercise an object registered only in the independent bundle table.
    let obj = vm.new_object(&bridge.metadata.class_to_type[&cls_obj]).unwrap();
    crate::native::world::reference::store_bundle(&mut vm, obj, Some(17)).unwrap();
    let bundle = crate::native::bind::assets::LiveBundle {
        index: 17, file: 0, wrapper: vm.root(obj).unwrap(), entries: vec![],
        preload: vec![], main: Default::default(), scenes: vec![], name: "QA".into(),
        manifest: None,
    };
    engine.bundles().unwrap().live.insert(obj, bundle);
    let n = state.lock().unwrap().handles.len();
    let wrapped = Value::Object(obj);
    let (ptr, returned) = bridge.round_trip_engine_wrapper(&mut m, &mut vm, &wrapped).unwrap();
    assert_eq!(returned, wrapped);
    let header = m.r64(ptr + 16).unwrap();
    assert_eq!(m.r32(header + 8).unwrap(), 1_000_017);
    assert_eq!(bridge.round_trip_engine_wrapper(&mut m, &mut vm, &wrapped).unwrap().0, ptr);
    bridge.retire_bundle_handles(&mut m).unwrap();
    assert_eq!(state.lock().unwrap().handles.len(), n + 1);
    engine.bundles().unwrap().live.remove(&obj);
    bridge.retire_bundle_handles(&mut m).unwrap();
    assert_eq!(m.r64(ptr + 16).unwrap(), 0);
    assert!(!m.heap.contains_key(&header));
    assert_eq!(state.lock().unwrap().handles.len(), n);

    // il2cpp_object_new can run .cctor before it returns. Model a nested
    // engine call (Time.time), then tail-call the ordinary mock allocator.
    let entry = m.region(4096).unwrap();
    let observed = m.alloc(8).unwrap();
    let alloc = m.exports["il2cpp_object_new"];
    let clock = m.r64(icall_table).unwrap();
    let mut code = vec![0x51, 0x48,0x83,0xec,0x20, 0x48,0xb8]; // save rcx + shadow space
    code.extend(clock.to_le_bytes());
    code.extend([0xff,0xd0,0x48,0xba]); // call rax, mov rdx, observed
    code.extend(observed.to_le_bytes());
    code.extend([0xf3,0x0f,0x11,0x02,0x48,0x83,0xc4,0x20,0x59,0x48,0xb8]);
    code.extend(alloc.to_le_bytes());
    code.extend([0xff,0xe0]);
    m.write(entry,&code).unwrap();
    m.executable(entry,4096).unwrap();
    m.exports.insert("il2cpp_object_new".into(),entry);
    drop(m);
    let _guard=ActiveGuard::enter(&bridge);
    let new_id=crate::native::bind::core::create_game_object(&engine,&mut vm,None,"Nested",false).unwrap();
    let receiver=engine.world().unwrap().wrapper(new_id).unwrap();
    let raw=bridge.receiver_to_guest(&mut vm,&receiver).unwrap();
    assert_eq!(bridge.machine.borrow_mut().r32(observed).unwrap(),12.5f32.to_bits());
    assert_eq!(bridge.receiver_to_guest(&mut vm,&receiver).unwrap(),raw);
    assert_eq!(engine.world().unwrap().obj(new_id).unwrap().name,"Nested");
    bridge.verify_nested_references(&mut vm, &receiver, raw).unwrap();
    assert_ne!(bridge.machine.borrow_mut().r64(raw + 16).unwrap(), 0);
    let collections = vm.heap.stats().collections;
    engine.world().unwrap().forget(&mut vm, new_id).unwrap().unwrap();
    bridge.retire_managed(&vm).unwrap();
    assert_eq!(vm.heap.stats().collections, collections);
    assert_eq!(bridge.machine.borrow_mut().r64(raw + 16).unwrap(), 0);
    bridge.retire_world_objects().unwrap();
}

/// Use the same three weighted vertices as the original Mono DLL test.
/// Both calls pass Win64 pointers, including a nested palette pointer
/// and the fifth argument on the stack.
fn verify_sprite_skin(bridge: &GuestBridge, vm: &mut Runtime, go: i32, table: u64) {
    use crate::native::bind::{core, material, props, sprite_data};
    use glam::Mat4;
    let e = &bridge.engine;
    let ty = |name: &str| e.managed_type(vm, name).unwrap();
    let (mat, sprite, renderer) = (
        ty("UnityEngine.Material"),
        ty("UnityEngine.Sprite"),
        ty("UnityEngine.SpriteRenderer"),
    );
    let mat = vm.new_object(&mat).unwrap();
    let mid = material::new_asset(e, vm, mat, 21, "Sprites-Default", Default::default()).unwrap();
    e.gfx().unwrap().materials.insert(mid, Default::default());
    let sprite = vm.new_object(&sprite).unwrap();
    let sid = material::new_asset(e, vm, sprite, 213, "Skin", sprite_data::test_sprite()).unwrap();
    let rid = core::add_component(e, vm, go, &renderer).unwrap();
    props::set_object(e, rid, "m_Sprite", &Value::Object(sprite)).unwrap();
    let renderer = e.world().unwrap().wrapper(rid).unwrap();
    let obj = bridge.receiver_to_guest(vm, &renderer).unwrap();
    let bytes: Vec<_> = [
        Mat4::from_scale(Vec3::splat(2.)),
        Mat4::from_translation(Vec3::Y * 4.),
    ]
    .into_iter()
    .flat_map(|m| m.to_cols_array())
    .flat_map(f32::to_le_bytes)
    .collect();
    let (header, p, array, entry) = {
        let mut m = bridge.machine.borrow_mut();
        let p = m.alloc(176).unwrap();
        m.write(p, &bytes).unwrap();
        m.w64(p + 128, p).unwrap();
        m.w32(p + 136, 2).unwrap();
        for i in 0..6 {
            m.w32(p + 144 + 4 * i, ((i + 1) as f32).to_bits()).unwrap();
        }
        let array = bridge.guest.new_array(&mut m, 0x40e1, 1).unwrap();
        m.w64(array + 32, obj).unwrap();
        // Tail jump so the call keeps all Win64 arguments in place.
        let entry = m.region(4096).unwrap();
        for i in 0..2 {
            let mut code = vec![0x48, 0xb8];
            code.extend(m.r64(table + 88 + i * 8).unwrap().to_le_bytes());
            code.extend([0xff, 0xe0]);
            m.write(entry + i * 16, &code).unwrap();
        }
        m.executable(entry, 4096).unwrap();
        (m.r64(obj + 16).unwrap(), p, array, entry)
    };
    assert!(vm.read_native(p as usize, bytes.len()).is_err());
    assert_eq!(super::guest_object_id(e, header).unwrap(), Some(rid));
    assert!(super::guest_object_id(e, p + 128).is_err());
    {
        let _park = bridge.runtime_slot.park(vm).unwrap();
        bridge.drive_guest_call(entry, &[header, p, 2]).unwrap();
    }
    {
        let mut m = bridge.machine.borrow_mut();
        m.write(p, &bytes[64..]).unwrap();
        m.write(p + 64, &bytes[..64]).unwrap();
    }
    let draw = |vm: &mut Runtime| sprite_data::geometry(e, vm, sid, rid).unwrap().unwrap();
    assert_eq!(draw(vm).vertices[0].0, Vec3::new(1.25, 3., 0.));
    {
        let _park = bridge.runtime_slot.park(vm).unwrap();
        bridge
            .drive_guest_call(entry + 16, &[array, p + 128, p + 136, p + 144, 1])
            .unwrap();
    }
    bridge.machine.borrow_mut().dealloc(p);
    let mesh = draw(vm);
    assert_eq!(mesh.vertices[0].0, Vec3::new(1.75, 1., 0.));
    assert_eq!(mesh.triangles, [[0, 1, 2]]);
    crate::native::lifecycle::destroy_now(e, vm, rid).unwrap();
    assert!(super::guest_object_id(e, header).is_err());
    bridge.retire_world_objects().unwrap();
}

#[test]
fn guest_user32_virtual_view_roundtrips_points_rects_and_buttons() {
    for jit in [false, true] {
        let mut m = Machine::new(Box::new(NoFiles), jit).unwrap();
        m.start().unwrap();
        let load = m.stub("LoadLibraryW");
        let proc = m.stub("GetProcAddress");
        let dll = m.new_wstr("USER32.dll").unwrap();
        assert_eq!(m.call(load, &[dll]).unwrap(), 0);
        let e = empty_engine("2021.3.1f1", [1280, 720]);
        crate::native::bind::win32::guest::install(&mut m, &e);
        let handle = m.call(load, &[dll]).unwrap();
        assert_ne!(handle, 0);
        let resolve = |m: &mut Machine, name: &str| {
            let symbol = m.new_cstr(name).unwrap();
            m.call(proc, &[handle, symbol]).unwrap()
        };
        assert_eq!(resolve(&mut m, "GetTickCount64"), 0);
        assert_eq!(resolve(&mut m, "SendInput"), 0);
        let foreground = resolve(&mut m, "GetForegroundWindow");
        let window = m.call(foreground, &[]).unwrap();
        assert_ne!(window, 0);
        let find = resolve(&mut m, "FindWindowW");
        let class = m.new_wstr("UnityWndClass").unwrap();
        assert_eq!(m.call(find, &[class, 0]).unwrap(), window);
        let rect = resolve(&mut m, "GetWindowRect");
        let buffer = m.alloc(20).unwrap();
        m.write(buffer, &[0xa5; 20]).unwrap();
        assert_eq!(m.call(rect, &[0, buffer]).unwrap(), 0);
        assert_eq!(m.read(buffer, 20).unwrap(), [0xa5; 20]);
        assert_eq!(m.call(rect, &[window, buffer]).unwrap(), 1);
        assert_eq!(m.r64(buffer).unwrap(), 0);
        assert_eq!(m.r32(buffer + 8).unwrap(), 1280);
        assert_eq!(m.r32(buffer + 12).unwrap(), 720);
        assert_eq!(m.r32(buffer + 16).unwrap(), 0xa5a5a5a5);
        let set = resolve(&mut m, "SetCursorPos");
        let get = resolve(&mut m, "GetCursorPos");
        assert_eq!(m.call(set, &[(-13i32) as u64, 101]).unwrap(), 1);
        assert_eq!(e.input().unwrap().mouse, glam::Vec2::new(-13., 619.));
        assert_eq!(m.call(get, &[0]).unwrap(), 0);
        assert_eq!(m.call(get, &[buffer]).unwrap(), 1);
        for name in ["ClientToScreen", "ScreenToClient"] {
            let convert = resolve(&mut m, name);
            assert_eq!(m.call(convert, &[window, buffer]).unwrap(), 1);
            assert_eq!(m.r32(buffer).unwrap() as i32, -13);
            assert_eq!(m.r32(buffer + 4).unwrap(), 101);
        }
        assert_eq!(m.r32(buffer + 8).unwrap(), 1280);
        let event = resolve(&mut m, "mouse_event");
        m.call(event, &[0x02, 0, 0, 0, 0]).unwrap();
        assert!(e.input().unwrap().pressed[0]);
        m.call(event, &[0x04, 0, 0, 0, 0]).unwrap();
        assert!(e.input().unwrap().released[0]);
        assert!(!e.input().unwrap().buttons[0]);
    }
}
