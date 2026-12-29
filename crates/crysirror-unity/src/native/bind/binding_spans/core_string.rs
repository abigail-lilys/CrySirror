// SPDX-License-Identifier: MPL-2.0
//! Linux x64 6000.7.0f1, BindingsAllocator: 0x3008e50 reports a
//! 40-byte stride. 0x3008fc0 converts the UTF-8 byte count at +16
//! (heap) or 31 minus the last byte of inline storage back to UTF-16.
//! 0xe6fec0 walks an array with the same stride before freeing its base.
use super::super::managed_utf16;
use super::*;

const SIZE: usize = 40;
const INLINE: usize = 31;

impl Allocator {
    fn set_core_string(&self, vm: &mut Runtime, slot: usize, text: &str) -> R<()> {
        let mut live = lock(&self.0, "bindings allocations")?;
        let Some((&base, block)) = live.range_mut(..=slot).next_back() else {
            return Err(host("unowned core string buffer"));
        };
        let offset = slot - base;
        if offset % SIZE != 0 || block.bytes.saturating_sub(offset) < SIZE {
            return Err(host("invalid core string slot"));
        }
        let mut bytes = [0u8; SIZE];
        bytes[32] = 1;
        let mut extra = None;
        if text.len() <= INLINE {
            bytes[..text.len()].copy_from_slice(text.as_bytes());
            bytes[INLINE] = (INLINE - text.len()) as u8;
        } else {
            let length = text.len();
            let ptr = vm.allocate_domain_storage(length + 1, 8)?;
            if let Err(error) = vm
                .write_native(ptr, text.as_bytes())
                .and_then(|_| vm.write_native(ptr + length, &[0]))
            {
                vm.release_domain_storage(ptr)?;
                return Err(error);
            }
            extra = Some(ptr);
            bytes[..8].copy_from_slice(&(ptr as u64).to_le_bytes());
            bytes[8..16].copy_from_slice(&(length as u64).to_le_bytes());
            bytes[16..24].copy_from_slice(&(length as u64).to_le_bytes());
            bytes[INLINE] = 0x40;
        }
        if let Err(error) = vm.write_native(slot, &bytes) {
            if let Some(ptr) = extra {
                vm.release_domain_storage(ptr)?;
            }
            return Err(error);
        }
        if let Some(old) = block.strings.remove(&slot) {
            vm.release_domain_storage(old)?;
        }
        if let Some(ptr) = extra {
            block.strings.insert(slot, ptr);
        }
        Ok(())
    }

    fn free_core_strings(&self, vm: &mut Runtime, base: usize, count: usize) -> R<()> {
        if base == 0 && count == 0 {
            return Ok(());
        }
        {
            let live = lock(&self.0, "bindings allocations")?;
            let bytes = live
                .get(&base)
                .ok_or_else(|| host("unknown core string allocation"))?
                .bytes;
            if count.checked_mul(SIZE).map(|n| n.max(1)) != Some(bytes) {
                return Err(host("core string allocation size mismatch"));
            }
        }
        self.release(vm, base)
    }
}

fn read(vm: &mut Runtime, ptr: usize) -> R<String> {
    vm.check_owned_guest_range(ptr, SIZE)?;
    let image = vm.read_native(ptr, SIZE)?;
    let tag = image[INLINE];
    let data = if tag <= 31 {
        image[..INLINE - tag as usize].to_vec()
    } else if tag >= 0x40 {
        let field = |i| u64::from_le_bytes(image[i..i + 8].try_into().unwrap()) as usize;
        let address = field(0);
        let size = field(16);
        vm.check_owned_guest_range(address, size)?;
        vm.read_native(address, size)?
    } else {
        return Err(host("invalid inline core string length"));
    };
    String::from_utf8(data).map_err(|_| host("malformed core string UTF-8"))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, allocator: &Allocator) {
    let Ok(ty) = e.managed_type(vm, ALLOC) else {
        return;
    };
    if vm
        .find_method(ty.assembly, ALLOC, "SizeOfCoreString", 0)
        .is_err()
    {
        return;
    }
    let Ok(span) = e.managed_type(vm, SPAN) else {
        return;
    };
    // These three native methods take byrefs to ManagedSpanWrapper. Leave the
    // original string wrappers to CIL, including null/empty handling and Free.
    use crysirror_dotnet::clr::metadata::TypeSig;
    let ptr = TypeSig::Ptr(Box::new(TypeSig::Void));
    let Some(param) = vm
        .find_method(ty.assembly, ALLOC, "AllocateCoreString_Injected", 1)
        .ok()
        .and_then(|m| {
            vm.assembly(ty.assembly)
                .ok()?
                .method(m.token)
                .ok()?
                .signature
                .params
                .first()
                .cloned()
        })
    else {
        return;
    };
    let Some((sig, actual_span)) = managed_utf16::parameter(vm, ty.assembly, &param) else {
        return;
    };
    if actual_span != span {
        return;
    }
    for (name, params, ret) in [
        (
            "AllocateCoreString_Injected",
            vec![sig.clone()],
            ptr.clone(),
        ),
        (
            "SetCoreStringBuffer_Injected",
            vec![ptr.clone(), sig.clone()],
            TypeSig::Void,
        ),
        (
            "GetStringForCoreString_Injected",
            vec![ptr.clone(), sig],
            TypeSig::Void,
        ),
    ] {
        let Ok(m) = vm.find_method(ty.assembly, ALLOC, name, params.len()) else {
            return;
        };
        if !vm
            .assembly(ty.assembly)
            .and_then(|module| module.method(m.token))
            .is_ok_and(|m| super::super::matches_static_icall(m, &params, &ret))
        {
            return;
        }
    }
    on(vm, e, ALLOC, &["SizeOfCoreString"], 0, true, |_, _, _| {
        Ok(Some(Value::I32(SIZE as i32)))
    });
    let alloc = allocator.clone();
    let span_in = span.clone();
    vm.bind_named(
        ALLOC,
        "AllocateCoreString_Injected",
        1,
        true,
        move |vm, a| {
            let text = managed_utf16::read(vm, &a[0], &span_in, usize::MAX)?.unwrap_or_default();
            let p = alloc.allocate(vm, SIZE)?;
            if let Err(error) = alloc.set_core_string(vm, p, &text) {
                alloc.release(vm, p)?;
                return Err(error);
            }
            Ok(Some(Value::NativeInt(p as isize)))
        },
    );
    let alloc = allocator.clone();
    vm.bind_named(
        ALLOC,
        "SetCoreStringBuffer_Injected",
        2,
        true,
        move |vm, a| {
            let text = managed_utf16::read(vm, &a[1], &span, usize::MAX)?.unwrap_or_default();
            alloc.set_core_string(vm, a[0].as_native_int()? as usize, &text)?;
            Ok(None)
        },
    );
    let alloc = allocator.clone();
    vm.bind_named(
        ALLOC,
        "GetStringForCoreString_Injected",
        2,
        true,
        move |vm, a| {
            let text = read(vm, a[0].as_native_int()? as usize)?;
            alloc.write_string(vm, &a[1], &text)?;
            Ok(None)
        },
    );
    let alloc = allocator.clone();
    on(
        vm,
        e,
        ALLOC,
        &["FreeCoreString"],
        1,
        true,
        move |_, vm, a| {
            let p = a[0].as_native_int()? as usize;
            if p != 0 {
                alloc.free_core_strings(vm, p, 1)?;
            }
            Ok(None)
        },
    );
    let alloc = allocator.clone();
    on(
        vm,
        e,
        ALLOC,
        &["FreeCoreStringArray"],
        2,
        true,
        move |_, vm, a| {
            let count =
                usize::try_from(a[1].as_i32()?).map_err(|_| host("negative string count"))?;
            alloc.free_core_strings(vm, a[0].as_native_int()? as usize, count)?;
            Ok(None)
        },
    );
    if vm.find_method(ty.assembly, ALLOC, "MemClear", 2).is_ok() {
        on(vm, e, ALLOC, &["MemClear"], 2, true, |_, vm, a| {
            let p = a[0].as_native_int()? as usize;
            let n = a[1].as_i32()? as u32 as usize;
            vm.check_owned_guest_range(p, n)?;
            const ZERO: [u8; 4096] = [0; 4096];
            for i in (0..n).step_by(ZERO.len()) {
                vm.write_native(p + i, &ZERO[..(n - i).min(ZERO.len())])?;
            }
            Ok(None)
        });
    }
}

#[test]
#[ignore = "requires original 6000.5–7 Linux Mono modules"]
fn original_core_string_allocator() -> anyhow::Result<()> {
    use super::super::extras::get_field;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "Unity.Scripting",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
    ] {
        let file = dir.join(format!("{name}.dll"));
        if file.exists() {
            vm.load_assembly(&std::fs::read(file)?)?;
        }
    }
    let e = crate::native::session::empty_engine_for_target(&version, [320, 240], Some(24));
    crate::native::bind::install(&mut vm, &e);
    let asm = e.managed_type(&vm, ALLOC)?.assembly;
    let call =
        |vm: &mut Runtime, name: &str, args: &[Value]| vm.invoke_static(asm, ALLOC, name, args);
    assert_eq!(
        call(&mut vm, "SizeOfCoreString", &[])?.unwrap().as_i32()?,
        40
    );
    let mut items = vec![Value::Null];
    for s in [
        "",
        "日🌸",
        "1234567890123456789012345678901",
        "12345678901234567890123456789012",
        "先頭\0末尾と長い文字列を保持する",
    ] {
        items.push(Value::Object(vm.string(s)?));
    }
    let string = vm.builtin("System.String");
    let array = Value::Object(vm.new_array(string, items.clone())?);
    let span = call(&mut vm, "AllocateCoreStringArray", &[array])?.unwrap();
    let base = get_field(&mut vm, &span, "begin")?.as_native_int()?;
    assert_eq!(
        get_field(&mut vm, &span, "length")?.as_i32()?,
        items.len() as i32
    );
    let mut children = Vec::new();
    for (i, s) in items.iter().enumerate() {
        let p = base + i as isize * SIZE as isize;
        let raw = vm.read_native(p as usize, SIZE)?;
        let expected = if s.is_null() {
            String::new()
        } else {
            String::from_utf16(&vm.string_value(s)?)?
        };
        if expected.len() <= 31 {
            assert_eq!(raw[31], (31 - expected.len()) as u8);
            assert_eq!(&raw[..expected.len()], expected.as_bytes());
        } else {
            assert_eq!(raw[31], 64);
            let child = u64::from_le_bytes(raw[..8].try_into().unwrap()) as usize;
            assert_eq!(vm.read_native(child, expected.len())?, expected.as_bytes());
            children.push(child);
        }
        let actual = call(&mut vm, "GetStringForCoreString", &[Value::NativeInt(p)])?.unwrap();
        assert!(!actual.is_null());
        assert_eq!(
            vm.string_value(&actual)?,
            expected.encode_utf16().collect::<Vec<_>>()
        );
    }
    assert!(
        call(
            &mut vm,
            "FreeCoreStringArray",
            &[Value::NativeInt(base), Value::I32(-1)]
        )
        .is_err()
    );
    call(
        &mut vm,
        "FreeCoreStringArray",
        &[Value::NativeInt(base), Value::I32(items.len() as i32)],
    )?;
    for p in children {
        assert!(vm.check_owned_guest_range(p, 1).is_err());
    }
    let p = call(&mut vm, "AllocateCoreString", &[items[4].clone()])?.unwrap();
    let slot = p.as_native_int()? as usize;
    let child = u64::from_le_bytes(vm.read_native(slot, 8)?.try_into().unwrap()) as usize;
    call(
        &mut vm,
        "SetCoreStringBuffer",
        &[p.clone(), items[2].clone()],
    )?;
    assert!(vm.check_owned_guest_range(child, 1).is_err());
    assert_eq!(read(&mut vm, slot)?, "日🌸");
    call(&mut vm, "FreeCoreString", std::slice::from_ref(&p))?;
    assert!(call(&mut vm, "FreeCoreString", &[p]).is_err());
    if vm.find_method(asm, ALLOC, "MemClear", 2).is_ok() {
        let ptr = vm.allocate_domain_storage(4101, 8)?;
        vm.write_native(ptr, &[0xcc; 4101])?;
        let start = Value::NativeInt(ptr as isize + 1);
        assert!(call(&mut vm, "MemClear", &[start.clone(), Value::I32(4101)]).is_err());
        assert_eq!(vm.read_native(ptr, 4101)?, vec![0xcc; 4101]);
        call(&mut vm, "MemClear", &[start, Value::I32(4099)])?;
        let bytes = vm.read_native(ptr, 4101)?;
        assert_eq!((bytes[0], bytes[4100]), (0xcc, 0xcc));
        assert!(bytes[1..4100].iter().all(|&x| x == 0));
        vm.release_domain_storage(ptr)?;
    }
    Ok(())
}
