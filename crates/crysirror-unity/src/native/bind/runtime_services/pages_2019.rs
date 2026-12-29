// SPDX-License-Identifier: MPL-2.0
//! Baselib page allocations over CLR domain storage.
//!
//! Validation follows the Windows player (E84960/E84B80/E84E50): the only
//! page size is 4096, alignment is a nonzero power of two in pages, a zero
//! page count is InvalidPageCount, ranges of 0x7FFFFFFF0000 bytes or more
//! are InvalidAddressRange and unknown states UnsupportedPageState. The
//! first error recorded in an error state is kept. Pages start zeroed.
//! Permission transitions are enforced on guest access. The CLR keeps
//! page rights with the allocation, including across borrowed views.
use super::*;
use std::sync::{Arc, Mutex};

const OWNER: &str = "Unity.Baselib.LowLevel.Binding";
const PAGE: u64 = 4096;
const OUT_OF_MEMORY: i32 = 0x0100_0000;
const INVALID_ADDRESS_RANGE: i32 = 0x0100_0002;
const UNSUPPORTED_ALIGNMENT: i32 = 0x0200_0000;
const INVALID_PAGE_SIZE: i32 = 0x0200_0001;
const INVALID_PAGE_COUNT: i32 = 0x0200_0002;
const UNSUPPORTED_PAGE_STATE: i32 = 0x0200_0003;
const RANGE_LIMIT: u64 = 0x7FFF_FFFF_0000;

#[derive(Default)]
pub(super) struct Pages {
    next_buffer: isize,
    registered: BTreeMap<isize, (usize, usize)>,
    /// Allocation base -> page count.
    live: BTreeMap<usize, usize>,
}

impl Pages {
    pub(super) fn register(&mut self, ptr: usize, size: u64, count: u64) -> Option<isize> {
        if size != PAGE || count == 0 || self.live.get(&ptr).copied()? as u64 != count {
            return None;
        }
        let len = usize::try_from(size.checked_mul(count)?).ok()?;
        self.next_buffer = self.next_buffer.checked_add(1)?;
        self.registered.insert(self.next_buffer, (ptr, len));
        Some(self.next_buffer)
    }

    pub(super) fn deregister(&mut self, id: isize) {
        self.registered.remove(&id);
    }

    pub(super) fn slice(&self, id: isize, offset: u32, size: u32) -> Option<usize> {
        let &(base, length) = self.registered.get(&id)?;
        let offset = offset as usize;
        if offset.checked_add(size as usize)? > length {
            return None;
        }
        base.checked_add(offset)
    }
}

/// Windows 2019.4 puts code first. On the 6000.7 Linux player it follows
/// the source location and two u64 fields (+40, 0x305ce3c).
pub(super) struct ErrorSlot {
    ptr: usize,
    len: usize,
    offset: usize,
}

impl ErrorSlot {
    pub(super) fn new(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Self> {
        let ptr = v.as_native_int()? as usize;
        let ty = e.managed_type(vm, "Unity.Baselib.LowLevel.Binding+Baselib_ErrorState")?;
        for field in vm.instance_fields(&ty)? {
            if vm.assembly(field.assembly)?.field(field.token)?.name == "code" {
                let offset = vm
                    .field_native_offset(&field)?
                    .ok_or_else(|| host("Baselib error code offset"))?;
                let len = vm
                    .unmanaged_size(&ty)?
                    .ok_or_else(|| host("Baselib error state size"))?;
                if offset + 4 > len || len > 128 {
                    return Err(host("invalid Baselib error layout"));
                }
                if ptr != 0 {
                    vm.check_owned_guest_range(ptr, len)?;
                }
                return Ok(Self { ptr, len, offset });
            }
        }
        Err(host("missing Baselib error code"))
    }
    pub(super) fn code(&self, vm: &mut Runtime) -> R<i32> {
        if self.ptr == 0 {
            return Ok(0);
        }
        Ok(i32::from_le_bytes(
            vm.read_native(self.ptr + self.offset, 4)?
                .try_into()
                .unwrap(),
        ))
    }
    pub(super) fn failed(&self, vm: &mut Runtime) -> R<bool> {
        Ok(self.code(vm)? != 0)
    }
    pub(super) fn fail(&self, vm: &mut Runtime, code: i32) -> R<()> {
        if self.ptr != 0 && !self.failed(vm)? {
            let mut bytes = vec![0; self.len];
            bytes[self.offset..self.offset + 4].copy_from_slice(&code.to_ne_bytes());
            vm.write_native(self.ptr, &bytes)?;
        }
        Ok(())
    }
}

fn u64_arg(v: &Value) -> R<u64> {
    match v {
        Value::I64(n) => Ok(*n as u64),
        other => Ok(other.as_native_int()? as u64),
    }
}

fn size_bytes(size: u64, count: u64, align: u64) -> Result<usize, i32> {
    if count == 0 {
        return Err(INVALID_PAGE_COUNT);
    }
    if size != PAGE {
        return Err(INVALID_PAGE_SIZE);
    }
    if !align.is_power_of_two()
        || size
            .checked_mul(align)
            .is_none_or(|v| v > isize::MAX as u64)
    {
        return Err(UNSUPPORTED_ALIGNMENT);
    }
    let length = size.checked_mul(count).ok_or(OUT_OF_MEMORY)?;
    if length >= RANGE_LIMIT {
        return Err(INVALID_ADDRESS_RANGE);
    }
    usize::try_from(length).map_err(|_| OUT_OF_MEMORY)
}

/// Baselib passes additional native protection bits to mmap/mprotect on
/// Linux (0x305cff6 and 0x305d59e). Apply R/W to guest storage only. An
/// executable guest page never confers host execution permission.
fn access(state: i32, extra: u32) -> Result<(bool, bool), i32> {
    let base = match state {
        0 | 1 => 0,
        2 => 1,
        4 => 3,
        18 => 5,
        20 => 7,
        _ => return Err(UNSUPPORTED_PAGE_STATE),
    };
    if extra & !7 != 0 {
        return Err(UNSUPPORTED_PAGE_STATE);
    }
    let flags = base | extra;
    Ok((flags & 1 != 0, flags & 2 != 0))
}

fn allocate(e: &Engine, vm: &mut Runtime, a: &[Value], pages: &Mutex<Pages>) -> R<Option<Value>> {
    let (size, count, align) = (u64_arg(&a[0])?, u64_arg(&a[1])?, u64_arg(&a[2])?);
    let state = a[3].as_i32()?;
    let extra = if a.len() == 7 {
        a[4].as_i32()? as u32
    } else {
        0
    };
    let err = ErrorSlot::new(e, vm, &a[a.len() - 2])?;
    let mut ptr = 0;
    if !err.failed(vm)? {
        match size_bytes(size, count, align).and_then(|len| access(state, extra).map(|v| (len, v)))
        {
            Err(code) => err.fail(vm, code)?,
            Ok((length, (read, write))) => {
                match vm.allocate_domain_storage(length, (size * align) as usize) {
                    Ok(base) => {
                        if let Err(error) =
                            vm.protect_domain_pages(base, length, read, write, false)
                        {
                            vm.release_domain_storage(base)?;
                            return Err(error);
                        }
                        ptr = base;
                    }
                    Err(crysirror_dotnet::clr::Error::ResourceLimit(_)) => {
                        err.fail(vm, OUT_OF_MEMORY)?
                    }
                    Err(crysirror_dotnet::clr::Error::Managed { type_name, .. })
                        if type_name == "System.OutOfMemoryException" =>
                    {
                        err.fail(vm, OUT_OF_MEMORY)?
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }
    let (size, count) = if ptr == 0 { (0, 0) } else { (size, count) };
    let fields = [
        ("ptr", Value::NativeInt(ptr as isize)),
        ("pageSize", Value::I64(size as i64)),
        ("pageCount", Value::I64(count as i64)),
    ];
    let result = super::super::physics::named(
        e,
        vm,
        "Unity.Baselib.LowLevel.Binding+Baselib_Memory_PageAllocation",
        &fields,
    )
    .and_then(|v| put(vm, &a[a.len() - 1], v));
    if ptr != 0 {
        if result.is_err() {
            vm.release_domain_storage(ptr)?;
        } else {
            crate::native::lock(pages, "Baselib pages")?
                .live
                .insert(ptr, count as usize);
        }
    }
    result.map(|_| None)
}

fn change(e: &Engine, vm: &mut Runtime, a: &[Value], pages: &Mutex<Pages>) -> R<Option<Value>> {
    let addr = a[0].as_native_int()? as usize;
    let (size, count) = (u64_arg(&a[1])?, u64_arg(&a[2])?);
    if addr == 0 || count == 0 {
        return Ok(None);
    }
    let state = a[3].as_i32()?;
    let extra = if a.len() == 6 {
        a[4].as_i32()? as u32
    } else {
        0
    };
    let err = ErrorSlot::new(e, vm, &a[a.len() - 1])?;
    if err.failed(vm)? {
        return Ok(None);
    }
    let (len, (read, write)) =
        match size_bytes(size, count, 1).and_then(|len| access(state, extra).map(|v| (len, v))) {
            Ok(v) => v,
            Err(code) => return err.fail(vm, code).map(|_| None),
        };
    let guard = crate::native::lock(pages, "Baselib pages")?;
    let valid = guard
        .live
        .range(..=addr)
        .next_back()
        .is_some_and(|(&base, &total)| {
            (addr - base).is_multiple_of(PAGE as usize)
                && ((addr - base) / PAGE as usize)
                    .checked_add(count as usize)
                    .is_some_and(|end| end <= total)
        });
    if !valid {
        return err.fail(vm, INVALID_ADDRESS_RANGE).map(|_| None);
    }
    vm.protect_domain_pages(addr, len, read, write, state == 0)?;
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) -> Arc<Mutex<Pages>> {
    let table = Arc::new(Mutex::new(Pages::default()));
    if !e.since(2019, 1) {
        return table;
    }
    let pages = table.clone();
    on(
        vm,
        e,
        OWNER,
        &["Baselib_Memory_GetPageSizeInfo"],
        1,
        true,
        |_, vm, a| {
            let out = a[0].as_native_int()?;
            if out != 0 {
                let words = [PAGE, PAGE, 0, 0, 0, 0, 0, 1];
                vm.write_native(
                    out as usize,
                    &words
                        .iter()
                        .flat_map(|w| w.to_ne_bytes())
                        .collect::<Vec<_>>(),
                )?;
            }
            Ok(None)
        },
    );
    for (name, arity) in [
        ("Baselib_Memory_AllocatePages_Injected", 6),
        ("Baselib_Memory_AllocatePagesEx_Injected", 7),
    ] {
        let p = pages.clone();
        on(vm, e, OWNER, &[name], arity, true, move |e, vm, a| {
            allocate(e, vm, a, &p)
        });
    }
    for (name, arity) in [
        ("Baselib_Memory_SetPageState", 5),
        ("Baselib_Memory_SetPageStateEx", 6),
    ] {
        let p = pages.clone();
        on(vm, e, OWNER, &[name], arity, true, move |e, vm, a| {
            change(e, vm, a, &p)
        });
    }
    on(
        vm,
        e,
        OWNER,
        &["Baselib_Memory_ReleasePages_Injected"],
        2,
        true,
        move |e, vm, a| {
            let alloc = crate::native::math::deref(vm, &a[0])?;
            let ptr = super::super::physics::member(vm, &alloc, "ptr")?.as_native_int()? as usize;
            let size = u64_arg(&super::super::physics::member(vm, &alloc, "pageSize")?)?;
            let count = u64_arg(&super::super::physics::member(vm, &alloc, "pageCount")?)?;
            if ptr == 0 || count == 0 {
                return Ok(None);
            }
            let err = ErrorSlot::new(e, vm, &a[1])?;
            if err.failed(vm)? {
                return Ok(None);
            }
            if let Err(code) = size_bytes(size, count, 1) {
                return err.fail(vm, code).map(|_| None);
            }
            let mut guard = crate::native::lock(&pages, "Baselib pages")?;
            if guard.live.get(&ptr).copied() != Some(count as usize) {
                return err.fail(vm, INVALID_ADDRESS_RANGE).map(|_| None);
            }
            vm.release_domain_storage(ptr)?;
            guard.live.remove(&ptr);
            guard.registered.retain(|_, (base, _)| *base != ptr);
            Ok(None)
        },
    );
    table
}

#[test]
#[ignore = "requires installed KKS 2019.4.9f1 CoreModule"]
fn installed_kks_2019_baselib_pages() -> anyhow::Result<()> {
    use super::super::physics::member;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = crate::native::session::empty_engine("2019.4.9f1", [640, 480]);
    crate::native::bind::install(&mut vm, &e);
    let err = vm.allocate_domain_storage(40, 16)?;
    let code = |vm: &mut Runtime| -> anyhow::Result<i32> {
        Ok(i32::from_ne_bytes(
            vm.read_native(err, 4)?.try_into().unwrap(),
        ))
    };
    let reset = |vm: &mut Runtime| vm.write_native(err, &[0; 40]);
    let allocate = |vm: &mut Runtime, size: i64, count: i64, align: i64, state: i32| {
        vm.invoke_static(
            core,
            OWNER,
            "Baselib_Memory_AllocatePages",
            &[
                Value::I64(size),
                Value::I64(count),
                Value::I64(align),
                Value::I32(state),
                Value::NativeInt(err as isize),
            ],
        )
    };

    let info = vm.allocate_domain_storage(64, 16)?;
    vm.invoke_static(
        core,
        OWNER,
        "Baselib_Memory_GetPageSizeInfo",
        &[Value::NativeInt(info as isize)],
    )?;
    let words: Vec<u64> = vm
        .read_native(info, 64)?
        .chunks_exact(8)
        .map(|c| u64::from_ne_bytes(c.try_into().unwrap()))
        .collect();
    assert_eq!(words, [4096, 4096, 0, 0, 0, 0, 0, 1]);

    let pages = allocate(&mut vm, 4096, 2, 1, 4)?.unwrap();
    assert_eq!(code(&mut vm)?, 0);
    let ptr = member(&vm, &pages, "ptr")?.as_native_int()? as usize;
    assert_ne!(ptr, 0);
    assert_eq!(ptr % 4096, 0);
    assert_eq!(vm.read_native(ptr, 8192)?, vec![0; 8192]);
    vm.write_native(ptr + 4095, &[7, 9])?;

    let set = |vm: &mut Runtime, addr: usize, count: i64, state: i32| {
        vm.invoke_static(
            core,
            OWNER,
            "Baselib_Memory_SetPageState",
            &[
                Value::NativeInt(addr as isize),
                Value::I64(4096),
                Value::I64(count),
                Value::I32(state),
                Value::NativeInt(err as isize),
            ],
        )
    };
    set(&mut vm, ptr + 4096, 1, 1)?;
    assert_eq!(code(&mut vm)?, 0);
    set(&mut vm, ptr, 3, 4)?;
    assert_eq!(code(&mut vm)?, INVALID_ADDRESS_RANGE);
    reset(&mut vm)?;
    set(&mut vm, ptr, 1, 3)?;
    assert_eq!(code(&mut vm)?, UNSUPPORTED_PAGE_STATE);
    reset(&mut vm)?;

    let rejected = allocate(&mut vm, 8192, 1, 1, 4)?.unwrap();
    assert_eq!(code(&mut vm)?, INVALID_PAGE_SIZE);
    assert_eq!(member(&vm, &rejected, "ptr")?, Value::NativeInt(0));
    reset(&mut vm)?;
    allocate(&mut vm, 4096, 0, 1, 4)?;
    assert_eq!(code(&mut vm)?, INVALID_PAGE_COUNT);
    reset(&mut vm)?;
    allocate(&mut vm, 4096, 1, 3, 4)?;
    assert_eq!(code(&mut vm)?, UNSUPPORTED_ALIGNMENT);
    reset(&mut vm)?;

    vm.invoke_static(
        core,
        OWNER,
        "Baselib_Memory_ReleasePages",
        &[pages.clone(), Value::NativeInt(err as isize)],
    )?;
    assert_eq!(code(&mut vm)?, 0);
    assert!(vm.read_native(ptr, 1).is_err());
    vm.invoke_static(
        core,
        OWNER,
        "Baselib_Memory_ReleasePages",
        &[pages, Value::NativeInt(err as isize)],
    )?;
    assert_eq!(code(&mut vm)?, INVALID_ADDRESS_RANGE);
    Ok(())
}

#[test]
#[ignore = "requires original UnityEngine.CoreModule.dll"]
fn original_baselib_pages_and_access_changes() -> anyhow::Result<()> {
    use super::super::physics::member;
    use std::{env, fs, path::PathBuf};
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let core = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    for m in [
        "UnityEngine.ManagedKernelModule.dll",
        "UnityEngine.ScriptingModule.dll",
    ] {
        if dir.join(m).exists() {
            vm.load_assembly(&fs::read(dir.join(m))?)?;
        }
    }
    let e = crate::native::session::empty_engine_for_target(&version, [320, 180], Some(24));
    crate::native::bind::install(&mut vm, &e);
    let status = vm.allocate_domain_storage(64, 8)?;
    let ptr = Value::NativeInt(status as isize);
    let slot = ErrorSlot::new(&e, &mut vm, &ptr)?;
    assert_eq!(slot.offset, 40);
    let alloc = |vm: &mut Runtime, count, align, state, extra| {
        vm.invoke_static(
            core,
            OWNER,
            "Baselib_Memory_AllocatePagesEx",
            &[
                Value::I64(4096),
                Value::I64(count),
                Value::I64(align),
                Value::I32(state),
                Value::I32(extra),
                ptr.clone(),
            ],
        )
    };
    let pages = alloc(&mut vm, 2, 2, 4, 0)?.unwrap();
    let base = member(&vm, &pages, "ptr")?.as_native_int()? as usize;
    assert_ne!(base, 0);
    assert_eq!(base % 8192, 0);
    vm.write_native(base + 4095, &[7, 9])?;
    let borrow = vm.borrow_native_buffer(base + 4095, 2)?;
    let change = |vm: &mut Runtime, page, state, extra| {
        vm.invoke_static(
            core,
            OWNER,
            "Baselib_Memory_SetPageStateEx",
            &[
                Value::NativeInt((base + page * 4096usize) as isize),
                Value::I64(4096),
                Value::I64(1),
                Value::I32(state),
                Value::I32(extra),
                ptr.clone(),
            ],
        )
    };
    change(&mut vm, 1usize, 2, 0)?;
    assert!(vm.write_native(base + 4095, &[1, 2]).is_err());
    assert!(vm.fill_guest_memory(base, 1, 4097).is_err());
    assert_eq!(vm.read_native_buffer_borrow(borrow)?, [7, 9]);
    change(&mut vm, 1usize, 1, 0)?;
    assert!(vm.read_native_buffer_borrow(borrow).is_err());
    assert!(vm.read_native(base + 4096, 1).is_err());
    assert_eq!(vm.read_native(base + 4095, 1)?, [7]);
    change(&mut vm, 1usize, 2, 2)?;
    vm.write_native(base + 4096, &[99])?;
    change(&mut vm, 1usize, 0, 0)?;
    change(&mut vm, 1usize, 4, 0)?;
    assert_eq!(vm.read_native_buffer_borrow(borrow)?, [7, 0]);
    assert!(!slot.failed(&mut vm)?);
    let code = |vm: &mut Runtime| -> R<i32> {
        Ok(i32::from_ne_bytes(
            vm.read_native(status + 40, 4)?.try_into().unwrap(),
        ))
    };
    vm.write_native(status + 48, &[99; 16])?;
    change(&mut vm, 2usize, 4, 0)?;
    assert_eq!(code(&mut vm)?, INVALID_ADDRESS_RANGE);
    alloc(&mut vm, 0, 1, 0, 0)?;
    assert_eq!(code(&mut vm)?, INVALID_ADDRESS_RANGE);
    assert_eq!(vm.read_native(status + 48, 16)?, [99; 16]);
    vm.fill_guest_memory(status, 0, 48)?;
    alloc(&mut vm, i64::MAX, 1, 4, 0)?;
    assert_eq!(code(&mut vm)?, OUT_OF_MEMORY);
    vm.fill_guest_memory(status, 0, 48)?;
    vm.invoke_static(core, OWNER, "Baselib_Memory_ReleasePages", &[pages, ptr])?;
    assert!(vm.read_native(base, 1).is_err());
    assert!(vm.read_native_buffer_borrow(borrow).is_err());
    Ok(())
}
