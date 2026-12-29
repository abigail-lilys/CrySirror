// SPDX-License-Identifier: MPL-2.0
//! Linux Mono 2023.2.22f1: 100cd10/100cec0/100cfb0 and fb3820/fb3b80.
//! Only the clip payload is stored. Sender, source and animator state are
//! populated at playback, never imported from the caller's transient event.
use super::*;
use crate::native::{bind::native_entry, math::put};
use crysirror_dotnet::clr::metadata::TypeSig as T;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
const CLIP: &str = "UnityEngine.AnimationClip";
const RECORD: &str = "UnityEngine.AnimationEventBlittable";
const GET: &str = "GetEventsInternal_Injected";
const SET: &str = "SetEventsInternal_Injected";
const FREE: &str = "FreeEventsInternal";
const SIZE: usize = 0x68;
const REFS: [(&str, usize); 3] = [
    ("m_FunctionName", 8),
    ("m_StringParameter", 16),
    ("m_ObjectReferenceParameter", 24),
];
type Access = fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>>;

fn decode(vm: &mut Runtime, e: &Engine, buf: &[u8]) -> R<Value> {
    let ty = e.managed_type(vm, "UnityEngine.AnimationEvent")?;
    let obj = vm.new_object(&ty)?;
    let word = |i: usize| i32::from_le_bytes(buf[i..i + 4].try_into().unwrap());
    vm.set_field(obj, "m_Time", Value::F32(f32::from_bits(word(0) as u32)))?;
    vm.set_field(
        obj,
        "m_FloatParameter",
        Value::F32(f32::from_bits(word(32) as u32)),
    )?;
    vm.set_field(obj, "m_IntParameter", Value::I32(word(36)))?;
    vm.set_field(obj, "m_MessageOptions", Value::I32(word(40)))?;
    for (name, i) in REFS {
        let id = i64::from_le_bytes(buf[i..i + 8].try_into().unwrap()) as isize;
        let v = vm
            .resolve_gc_handle(&Value::NativeInt(id))?
            .map_or(Value::Null, Value::Object);
        vm.set_field(obj, name, v)?;
    }
    Ok(Value::Object(obj))
}

fn encode(vm: &mut Runtime, v: &Value, handles: &mut Vec<isize>) -> R<[u8; SIZE]> {
    let o = v.as_object()?;
    let mut buf = [0; SIZE];
    for (key, i) in [("m_Time", 0), ("m_FloatParameter", 32)] {
        let val = crate::native::math::f32_arg(&vm.get_field(o, key)?)?;
        buf[i..i + 4].copy_from_slice(&val.to_le_bytes());
    }
    for (key, i) in [("m_IntParameter", 36), ("m_MessageOptions", 40)] {
        let val = vm.get_field(o, key)?.as_i32()?;
        buf[i..i + 4].copy_from_slice(&val.to_le_bytes());
    }
    for (key, i) in REFS {
        let v = vm.get_field(o, key)?;
        if !v.is_null() {
            let id = vm.create_rooted_gc_handle(v.as_object()?)?;
            handles.push(id);
            buf[i..i + 8].copy_from_slice(&(id as i64).to_le_bytes());
        }
    }
    Ok(buf)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, get: Access, set: Access) {
    if !vm.assemblies().any(|(_, m)| {
        m.name == "UnityEngine.CoreModule"
            && props::mono6::verified_linux_core(e, m.module_version_id)
    }) {
        return;
    }
    let Ok(ty) = e.managed_type(vm, CLIP) else {
        return;
    };
    let matches = |owner: &str, name: &str, args: &[T]| {
        native_entry(vm, ty.assembly, owner, name, args.len())
            .is_some_and(|s| !s.has_this && s.params == args && s.return_type == T::Void)
    };
    if !matches(
        CLIP,
        GET,
        &[T::I, T::ByRef(Box::new(T::I)), T::ByRef(Box::new(T::I4))],
    ) || !matches(CLIP, SET, &[T::I, T::Ptr(Box::new(T::Void)), T::I4])
        || !matches(RECORD, FREE, &[T::I])
    {
        return;
    }
    let blocks = Arc::new(Mutex::new(HashSet::<usize>::new()));
    let owned = blocks.clone();
    let engine = e.clone();
    let clip = ty.clone();
    vm.bind_named(CLIP, GET, 3, true, move |vm, a| {
        let obj = props::mono6::asset_receiver(&engine, vm, &clip, 74, &a[0])?;
        let arr = get(&engine, vm, &[obj])?.ok_or_else(|| host("missing animation events"))?;
        let _root = vm.root(arr.as_object()?)?;
        let items = vm.array_values(&arr)?;
        let n = i32::try_from(items.len()).map_err(|_| host("too many animation events"))?;
        if n == 0 {
            put(vm, &a[1], Value::NativeInt(0))?;
            put(vm, &a[2], Value::I32(0))?;
            return Ok(None);
        }
        let mut live = owned.lock().map_err(|_| host("clip event allocations"))?;
        let ptr = vm.allocate_domain_storage(items.len() * SIZE, 16)?;
        let mut handles = Vec::new();
        let publish = (|| -> R<()> {
            for (i, item) in items.iter().enumerate() {
                let buf = encode(vm, item, &mut handles)?;
                vm.write_native(ptr + i * SIZE, &buf)?;
            }
            put(vm, &a[2], Value::I32(n))?;
            put(vm, &a[1], Value::NativeInt(ptr as isize))
        })();
        if let Err(err) = publish {
            for id in handles {
                vm.free_gc_handle(id)?;
            }
            vm.release_domain_storage(ptr)?;
            return Err(err);
        }
        live.insert(ptr);
        Ok(None)
    });
    let engine = e.clone();
    vm.bind_named(CLIP, SET, 3, true, move |vm, a| {
        let obj = props::mono6::asset_receiver(&engine, vm, &ty, 74, &a[0])?;
        let n = usize::try_from(a[2].as_i32()?).map_err(|_| host("negative event count"))?;
        let addr = a[1].as_native_int()? as usize;
        let len = n
            .checked_mul(SIZE)
            .ok_or_else(|| host("event length overflow"))?;
        vm.check_owned_guest_range(addr, len)?;
        let mut items = Vec::new();
        for i in 0..n {
            let buf = vm.read_native(addr + i * SIZE, SIZE)?;
            items.push(decode(vm, &engine, &buf)?);
        }
        let elem = engine.managed_type(vm, "UnityEngine.AnimationEvent")?;
        let array = vm.new_array(elem, items)?;
        set(&engine, vm, &[obj, Value::Object(array)])
    });
    // DisposeEvents returns each handle to the managed GCHandlePool before
    // this call. Retiring them here would invalidate the pool's next lease.
    vm.bind_named(RECORD, FREE, 1, true, move |vm, a| {
        let ptr = a[0].as_native_int()? as usize;
        if ptr != 0 {
            let mut live = blocks.lock().map_err(|_| host("clip event allocations"))?;
            if !live.contains(&ptr) {
                return Err(host("unknown animation event buffer"));
            }
            vm.release_domain_storage(ptr)?;
            live.remove(&ptr);
        }
        Ok(None)
    });
}

#[test]
#[ignore = "original Linux 2023.2–6000.5 Mono modules"]
fn original_animation_event_buffers() -> anyhow::Result<()> {
    use crate::native::{bind, math::deref, session, text};
    use crysirror_dotnet::clr::value::ManagedByRef;
    use std::{env, fs, path::PathBuf};
    let mut vm = Runtime::with_game_config(Default::default());
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    for name in [
        "mscorlib",
        "netstandard",
        "Unity.Scripting",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
    ] {
        let p = dir.join(format!("{name}.dll"));
        if p.is_file() {
            vm.load_assembly(&fs::read(p)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.AnimationModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [64, 64], Some(24));
    bind::install(&mut vm, &e);
    let ty = vm.find_type(asm, CLIP)?;
    let obj = vm.new_object(&ty)?;
    let _clip = vm.root(obj)?;
    let ctor = vm.find_method(asm, CLIP, ".ctor", 0)?;
    vm.invoke(ctor, &[Value::Object(obj)])?;
    let ptr = vm.get_field(obj, "m_CachedPtr")?;
    let fn_name = e.string(&mut vm, "歩く")?.unwrap().as_object()?;
    let arg = e.string(&mut vm, "左")?.unwrap().as_object()?;
    let func = vm.create_rooted_gc_handle(fn_name)?;
    let param = vm.create_rooted_gc_handle(arg)?;
    let reference = vm.create_rooted_gc_handle(obj)?;
    let src = vm.allocate_domain_storage(SIZE * 2, 16)?;
    let mut bytes = [0u8; SIZE * 2];
    bytes[0..4].copy_from_slice(&2f32.to_le_bytes());
    bytes[8..16].copy_from_slice(&func.to_le_bytes());
    bytes[16..24].copy_from_slice(&param.to_le_bytes());
    bytes[24..32].copy_from_slice(&reference.to_le_bytes());
    bytes[32..36].copy_from_slice(&1.25f32.to_le_bytes());
    bytes[36..40].copy_from_slice(&(-123i32).to_le_bytes());
    bytes[40..44].copy_from_slice(&1i32.to_le_bytes());
    bytes[SIZE..SIZE + 4].copy_from_slice(&0.75f32.to_le_bytes());
    vm.write_native(src, &bytes)?;
    let store = |vm: &mut Runtime, count: i32| {
        vm.invoke_static(
            asm,
            CLIP,
            SET,
            &[
                ptr.clone(),
                Value::NativeInt(src as isize),
                Value::I32(count),
            ],
        )
    };
    store(&mut vm, 2)?;
    assert!(store(&mut vm, 3).is_err());
    assert!(store(&mut vm, -1).is_err());
    assert!(
        vm.invoke_static(asm, RECORD, FREE, &[Value::NativeInt(src as isize)])
            .is_err()
    );
    vm.release_domain_storage(src)?;
    for id in [func, param, reference] {
        vm.free_gc_handle(id)?;
    }
    let int = vm.builtin("System.Int32");
    let intptr = vm.builtin("System.IntPtr");
    let p = vm.new_array(intptr, vec![Value::NativeInt(-1)])?;
    let n = vm.new_array(int, vec![Value::I32(-1)])?;
    let _p = vm.root(p)?;
    let _n = vm.root(n)?;
    let args = [
        ptr.clone(),
        Value::ByRef(ManagedByRef::ArrayElement { array: p, index: 0 }),
        Value::ByRef(ManagedByRef::ArrayElement { array: n, index: 0 }),
    ];
    vm.invoke_static(asm, CLIP, GET, &args)?;
    let out = deref(&vm, &args[1])?.as_native_int()? as usize;
    assert_eq!(deref(&vm, &args[2])?, Value::I32(2));
    assert_eq!(vm.domain_storage_length(out), Some(SIZE * 2));
    let buf = vm.read_native(out, SIZE * 2)?;
    assert_eq!(buf[..4], 0.75f32.to_le_bytes());
    assert_eq!(buf[SIZE..SIZE + 4], 2f32.to_le_bytes());
    assert_eq!(buf[SIZE + 32..SIZE + 44], bytes[32..44]);
    // Model DisposeEvents' consumer side, retiring the borrowed handles
    // directly here instead of retaining them in the managed pool.
    for b in buf.chunks_exact(SIZE) {
        for (key, i) in REFS {
            let handle = isize::from_le_bytes(b[i..i + 8].try_into().unwrap());
            if handle == 0 {
                assert!(key == "m_ObjectReferenceParameter" && b[0..4] == 0.75f32.to_le_bytes());
                continue;
            }
            let value = Value::Object(vm.resolve_gc_handle(&Value::NativeInt(handle))?.unwrap());
            if key == "m_ObjectReferenceParameter" {
                assert_eq!(value, Value::Object(obj));
            } else if b[..4] == 2f32.to_le_bytes() {
                assert_eq!(text(&vm, &value)?, if i == 8 { "歩く" } else { "左" });
            }
            vm.free_gc_handle(handle)?;
        }
    }
    let free = [Value::NativeInt(out as isize)];
    vm.invoke_static(asm, RECORD, FREE, &free)?;
    assert!(vm.domain_storage_length(out).is_none());
    assert!(vm.invoke_static(asm, RECORD, FREE, &free).is_err());
    vm.invoke_static(asm, CLIP, SET, &[ptr, Value::NativeInt(0), Value::I32(0)])?;
    vm.invoke_static(asm, CLIP, GET, &args)?;
    assert_eq!(deref(&vm, &args[1])?, Value::NativeInt(0));
    assert_eq!(deref(&vm, &args[2])?, Value::I32(0));
    vm.invoke_static(asm, RECORD, FREE, &[Value::NativeInt(0)])?;
    Ok(())
}
