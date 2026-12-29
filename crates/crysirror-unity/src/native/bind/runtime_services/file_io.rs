// SPDX-License-Identifier: MPL-2.0
//! Baselib positioned I/O. Linux 6000.7 SyncOpen 305c630, handle
//! conversion 2c8b730, pread/pwrite 2c8b780/2c8b940, flush through close
//! 2c8bb00..2c8be00. Descriptors are domain-local and never host fds.
mod event_queue;
#[cfg(all(test, feature = "il2cpp-guest"))]
mod player_tests;
use super::pages_2019::ErrorSlot;
use super::*;
use crate::{
    native::bind::physics::{member, named},
    player_paths::{file_path, read_image},
};
use crysirror_core::path::VfsPath;
use crysirror_dotnet::clr::TypeHandle;
use std::sync::{Arc, Mutex};

const OWNER: &str = "Unity.Baselib.LowLevel.Binding";
const FILE: &str = "Unity.Baselib.LowLevel.Binding+Baselib_FileIO_SyncFile";
const ARG: i32 = 0x01000003;
const MEMORY: i32 = 0x01000000;
const PATH: i32 = 0x05000000;
const DENIED: i32 = 0x05000001;
const IO: i32 = 0x05000002;
const READ: i32 = 1;
const WRITE: i32 = 2;
const OPEN_ALWAYS: i32 = 4;
const CREATE_ALWAYS: i32 = 8;
type Io<T> = Result<T, i32>;

#[derive(Default)]
struct Files {
    next: u32,
    open: BTreeMap<isize, File>,
}
struct File {
    name: String,
    flags: i32,
}

fn path(vm: &mut Runtime, p: usize) -> Io<String> {
    if p == 0 {
        return Err(ARG);
    }
    let mut bytes = Vec::new();
    for i in 0..4096 {
        let b = vm
            .read_native(p.checked_add(i).ok_or(ARG)?, 1)
            .map_err(|_| ARG)?[0];
        if b == 0 {
            if bytes.is_empty() {
                return Err(PATH);
            }
            return String::from_utf8(bytes).map_err(|_| PATH);
        }
        bytes.push(b);
    }
    Err(PATH)
}

fn size(e: &Engine, p: &VfsPath) -> Io<u64> {
    let info = e
        .storage
        .metadata(p.mount(), p.relative())
        .map_err(|_| IO)?
        .ok_or(PATH)?;
    if info.is_directory {
        return Err(DENIED);
    }
    info.size.ok_or(IO)
}

fn replace(e: &Engine, p: &VfsPath, bytes: &[u8]) -> Io<()> {
    e.storage
        .write_atomic_existing_parent(p, bytes)
        .map_err(|_| IO)
}

impl File {
    fn open(e: &Engine, name: String, flags: i32) -> Io<Self> {
        if flags & (READ | WRITE) == 0
            || flags & (OPEN_ALWAYS | CREATE_ALWAYS) == OPEN_ALWAYS | CREATE_ALWAYS
        {
            return Err(ARG);
        }
        let file = Self { name, flags };
        let source = file.source(e)?;
        let metadata = e
            .storage
            .metadata(source.mount(), source.relative())
            .map_err(|_| IO)?;
        if metadata.as_ref().is_some_and(|m| m.is_directory) {
            return Err(DENIED);
        }
        let missing = metadata.is_none();
        if missing && flags & (OPEN_ALWAYS | CREATE_ALWAYS) == 0 {
            return Err(PATH);
        }
        if missing || flags & CREATE_ALWAYS != 0 {
            replace(e, &file.dest(e)?, &[])?;
        } else if flags & WRITE != 0 {
            file.dest(e)?;
        }
        Ok(file)
    }
    fn source(&self, e: &Engine) -> Io<VfsPath> {
        file_path(&*e.storage, &self.name, false).map_err(|_| PATH)
    }
    fn dest(&self, e: &Engine) -> Io<VfsPath> {
        file_path(&*e.storage, &self.name, true).map_err(|_| DENIED)
    }
    fn read(&self, e: &Engine, vm: &mut Runtime, offset: u64, ptr: usize, count: u64) -> Io<u64> {
        if ptr == 0 {
            return Err(ARG);
        }
        if count == 0 {
            return Ok(0);
        }
        if self.flags & READ == 0 || offset > i64::MAX as u64 {
            return Err(IO);
        }
        let source = self.source(e)?;
        let end = size(e, &source)?;
        let n = usize::try_from(count.min(end.saturating_sub(offset))).map_err(|_| MEMORY)?;
        if n == 0 {
            return Ok(0);
        }
        vm.check_owned_guest_range(ptr, n).map_err(|_| ARG)?;
        match e.storage.open_read(&source) {
            Ok(r) => {
                let mut buffer = vec![0; n.min(64 * 1024)];
                let mut done = 0;
                while done < n {
                    let len = (n - done).min(buffer.len());
                    let got = r
                        .read_at(offset + done as u64, &mut buffer[..len])
                        .map_err(|_| IO)?;
                    if got == 0 {
                        break;
                    }
                    vm.write_native(ptr + done, &buffer[..got])
                        .map_err(|_| ARG)?;
                    done += got;
                }
                Ok(done as u64)
            }
            Err(crysirror_core::Error::Unsupported(_)) => {
                let raw = read_image(&*e.storage, vm, &source).map_err(|_| IO)?;
                let start = usize::try_from(offset).map_err(|_| IO)?;
                let data = raw.get(start..).and_then(|b| b.get(..n)).ok_or(IO)?;
                vm.write_native(ptr, data).map_err(|_| ARG)?;
                Ok(n as u64)
            }
            Err(_) => Err(IO),
        }
    }
    fn modify(
        &self,
        e: &Engine,
        vm: &mut Runtime,
        end: u64,
        write: Option<(usize, usize)>,
    ) -> Io<()> {
        if self.flags & WRITE == 0 || end > i64::MAX as u64 {
            return Err(IO);
        }
        let dst = self.dest(e)?;
        let end = usize::try_from(end).map_err(|_| MEMORY)?;
        vm.heap
            .check_array_allocation_for_type(&TypeHandle::builtin(5), end, 1, &Value::I32(0))
            .map_err(|_| MEMORY)?;
        let mut bytes = if end == 0 {
            Vec::new()
        } else {
            read_image(&*e.storage, vm, &self.source(e)?).map_err(|_| IO)?
        };
        if end > bytes.len() || write.is_none() {
            bytes
                .try_reserve(end.saturating_sub(bytes.len()))
                .map_err(|_| MEMORY)?;
            bytes.resize(end, 0);
        }
        if let Some((ptr, len)) = write {
            bytes[end - len..end].copy_from_slice(&vm.read_native(ptr, len).map_err(|_| ARG)?);
        }
        replace(e, &dst, &bytes)
    }
}

fn publish(e: &Engine, vm: &mut Runtime, out: &Value, handle: isize) -> R<Option<Value>> {
    let value = named(e, vm, FILE, &[("handle", Value::NativeInt(handle))])?;
    put(vm, out, value)?;
    Ok(None)
}

#[derive(Clone, Copy)]
enum Op {
    Read,
    Write,
    Size,
    Resize,
    Flush,
    Close,
}
impl Op {
    fn perform(
        self,
        files: &mut Files,
        e: &Engine,
        vm: &mut Runtime,
        fd: isize,
        a: &[Value],
    ) -> Io<u64> {
        if fd == -1 {
            return Err(ARG);
        }
        let file = files.open.get(&fd).ok_or(IO)?;
        let num = |idx: usize| a[idx].as_i64().map(|v| v as u64).map_err(|_| ARG);
        match self {
            Op::Size => return size(e, &file.source(e)?),
            Op::Read | Op::Write => {
                let offset = num(1)?;
                let ptr = a[2].as_native_int().map_err(|_| ARG)? as usize;
                let count = num(3)?;
                if matches!(self, Op::Read) {
                    return file.read(e, vm, offset, ptr, count);
                }
                if ptr == 0 {
                    return Err(ARG);
                }
                if count > 0 {
                    let len = usize::try_from(count).map_err(|_| MEMORY)?;
                    vm.check_owned_guest_range(ptr, len).map_err(|_| ARG)?;
                    file.modify(
                        e,
                        vm,
                        offset.checked_add(count).ok_or(IO)?,
                        Some((ptr, len)),
                    )?;
                }
                return Ok(count);
            }
            Op::Resize => file.modify(e, vm, num(1)?, None)?,
            Op::Flush => {
                let p = file.source(e)?;
                e.storage.flush_file(&p).map_err(|_| IO)?;
            }
            Op::Close => {
                files.open.remove(&fd);
            }
        }
        Ok(0)
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    // Linux x64 2021.3.45f2 (7ae1c0..7ae2b3) and 2022.3.62f3
    // (724400..7244f3) use the same fifteen injected ABIs. The handles
    // are byref without the later [in] metadata flag. Dequeue bodies
    // 1855740/18f9050 consume the same 72-byte completion rows.
    let lts = match e.unity_version.as_str() {
        "2021.3.45f2" => Some([
            0x15, 0x48, 0x3e, 0x67, 0x6b, 0x1d, 0x82, 0x4f, 0xb5, 0x9a, 0xb0, 0x75, 0x7a, 0x77,
            0x4a, 0x1d,
        ]),
        "2022.3.62f3" => Some([
            0x22, 0x28, 0xa8, 0xc3, 0xa5, 0x90, 0x81, 0x4e, 0x98, 0xee, 0xe7, 0x53, 0x62, 0x86,
            0x28, 0x10,
        ]),
        _ => None,
    };
    // Linux 2023.1 / 2023.2 retain the same 15 injected signatures and
    // completion layouts as 2022.3. The readonly byrefs gain [in].
    let linux_2023 = e.unity_version.starts_with("2023.") && vm.assemblies().any(|(_, a)| {
        a.name == "UnityEngine.CoreModule"
            && super::super::props::mono6::verified_linux_core(e, a.module_version_id)
    });
    if e.build_target != Some(24)
        || !(e.since(6000, 0)
            || linux_2023
            || lts.is_some_and(|mvid| {
                vm.assemblies()
                    .any(|(_, a)| a.name == "UnityEngine.CoreModule" && a.module_version_id == mvid)
            }))
    {
        return;
    }
    event_queue::install(vm, e);
    let files = Arc::new(Mutex::new(Files::default()));
    let opened = files.clone();
    on(
        vm,
        e,
        OWNER,
        &["Baselib_FileIO_SyncOpen_Injected"],
        4,
        true,
        move |e, vm, a| {
            let err = ErrorSlot::new(e, vm, &a[2])?;
            if err.failed(vm)? {
                return publish(e, vm, &a[3], -1);
            }
            let name = path(vm, a[0].as_native_int()? as usize);
            let flags = a[1].as_i32()?;
            let mut table = crate::native::lock(&opened, "Baselib files")?;
            let file = match name.and_then(|name| File::open(e, name, flags)) {
                Ok(file) => file,
                Err(code) => {
                    err.fail(vm, code)?;
                    return publish(e, vm, &a[3], -1);
                }
            };
            let fd = table.next.max(3);
            if fd >= i32::MAX as u32 {
                err.fail(vm, 0x01000001)?;
                return publish(e, vm, &a[3], -1);
            }
            publish(e, vm, &a[3], fd as isize)?;
            table.next = fd + 1;
            table.open.insert(fd as isize, file);
            Ok(None)
        },
    );
    on(
        vm,
        e,
        OWNER,
        &["Baselib_FileIO_SyncFileFromNativeHandle_Injected"],
        3,
        true,
        |e, vm, a| {
            // Linux takes the low word of the native descriptor for type 1.
            // It is looked up only in our domain at use time, never passed to libc.
            let raw = a[0].as_i64()? as u32;
            let fd = if a[1].as_i32()? == 1 && raw != u32::MAX {
                raw as isize
            } else {
                -1
            };
            publish(e, vm, &a[2], fd)
        },
    );
    for (name, n, op) in [
        ("Baselib_FileIO_SyncRead_Injected", 5, Op::Read),
        ("Baselib_FileIO_SyncWrite_Injected", 5, Op::Write),
        ("Baselib_FileIO_SyncGetFileSize_Injected", 2, Op::Size),
        ("Baselib_FileIO_SyncSetFileSize_Injected", 3, Op::Resize),
        ("Baselib_FileIO_SyncFlush_Injected", 2, Op::Flush),
        ("Baselib_FileIO_SyncClose_Injected", 2, Op::Close),
    ] {
        let f = files.clone();
        on(vm, e, OWNER, &[name], n, true, move |e, vm, a| {
            let err = ErrorSlot::new(e, vm, &a[n - 1])?;
            let mut result = 0;
            if !err.failed(vm)? {
                let fd = member(vm, &a[0], "handle")?.as_native_int()?;
                let mut table = crate::native::lock(&f, "Baselib files")?;
                match op.perform(&mut table, e, vm, fd, a) {
                    Ok(n) => result = n,
                    Err(code) => err.fail(vm, code)?,
                }
            }
            Ok(matches!(op, Op::Read | Op::Write | Op::Size).then_some(Value::I64(result as i64)))
        });
    }
}

#[test]
#[ignore = "set UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION to a supported Linux Mono player"]
fn original_baselib_sync_files() -> anyhow::Result<()> {
    use crysirror_core::state::ClientId;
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
    let root = env::temp_dir().join(format!(
        "crys-baselib-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    let assets = root.join("assets");
    fs::create_dir_all(assets.join("UserData"))?;
    let original = assets.join("UserData/data.bin");
    fs::write(&original, b"abcde")?;
    fs::write(assets.join("immutable.bin"), b"keep")?;
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(&assets, &root.join("qa"))?;
    vfs.register(ClientId(1), "unity", "files")?;
    let mut e = crate::native::session::empty_engine_with_storage(
        &version,
        [320, 180],
        vfs.storage(ClientId(1))?,
    );
    Arc::get_mut(&mut e).unwrap().build_target = Some(24);
    crate::native::bind::install(&mut vm, &e);
    event_queue::exercise(&e, &mut vm, core)?;
    let status = vm.allocate_domain_storage(48, 8)?;
    let ptr = vm.allocate_domain_storage(256, 8)?;
    let buf = Value::NativeInt(ptr as isize);
    let error = |vm: &mut Runtime| -> R<i32> {
        let code = i32::from_ne_bytes(vm.read_native(status + 40, 4)?.try_into().unwrap());
        vm.fill_guest_memory(status, 0, 48)?;
        Ok(code)
    };
    let call = |vm: &mut Runtime, op: &str, args: &[Value]| {
        let mut values = args.to_vec();
        values.push(Value::NativeInt(status as isize));
        vm.invoke_static(core, OWNER, &format!("Baselib_FileIO_Sync{op}"), &values)
    };
    let open = |vm: &mut Runtime, name: &str, flags: i32| -> R<Value> {
        vm.write_native(ptr, format!("{name}\0").as_bytes())?;
        Ok(call(vm, "Open", &[buf.clone(), Value::I32(flags)])?.unwrap())
    };
    let path = "C:/game/UserData/data.bin";
    let f = open(&mut vm, path, READ | WRITE)?;
    assert_eq!(error(&mut vm)?, 0);
    let fd = member(&vm, &f, "handle")?.as_native_int()?;
    let from_native = |vm: &mut Runtime, kind| {
        vm.invoke_static(
            core,
            OWNER,
            "Baselib_FileIO_SyncFileFromNativeHandle",
            &[Value::I64(fd as i64), Value::I32(kind)],
        )
    };
    let invalid = from_native(&mut vm, 2)?.unwrap();
    assert_eq!(member(&vm, &invalid, "handle")?.as_native_int()?, -1);
    let alias = from_native(&mut vm, 1)?.unwrap();
    let xfer = |vm: &mut Runtime, f: &Value, op: &str, offset, count| -> R<i64> {
        call(
            vm,
            op,
            &[
                f.clone(),
                Value::I64(offset),
                buf.clone(),
                Value::I64(count),
            ],
        )?
        .unwrap()
        .as_i64()
    };
    // An outstanding Baselib error is sticky. In particular, the
    // write must not run even if the descriptor and range are valid.
    vm.write_native(ptr, b"XX")?;
    vm.write_native(status + 40, &DENIED.to_ne_bytes())?;
    assert_eq!(xfer(&mut vm, &alias, "Write", 0, 2)?, 0);
    assert_eq!(error(&mut vm)?, DENIED);
    assert_eq!(xfer(&mut vm, &alias, "Read", 0, 2)?, 2);
    assert_eq!(vm.read_native(ptr, 2)?, b"ab");
    vm.write_native(ptr, b"XY")?;
    assert_eq!(xfer(&mut vm, &f, "Write", 1, 2)?, 2);
    call(&mut vm, "SetFileSize", &[alias.clone(), Value::I64(8)])?;
    call(&mut vm, "Flush", &[alias.clone()])?;
    assert_eq!(error(&mut vm)?, 0);
    assert_eq!(
        call(&mut vm, "GetFileSize", &[f.clone()])?
            .unwrap()
            .as_i64()?,
        8
    );
    vm.fill_guest_memory(ptr, 0xaa, 10)?;
    assert_eq!(xfer(&mut vm, &alias, "Read", 1, 9)?, 7);
    assert_eq!(vm.read_native(ptr, 8)?, b"XYde\0\0\0\xaa");
    assert_eq!(xfer(&mut vm, &f, "Read", 10, 1)?, 0);
    call(&mut vm, "Close", &[alias])?;
    assert_eq!(error(&mut vm)?, 0);
    assert_eq!(xfer(&mut vm, &f, "Read", 0, 2)?, 0);
    assert_eq!(error(&mut vm)?, IO);
    let f = open(&mut vm, path, READ | OPEN_ALWAYS)?;
    assert_eq!(xfer(&mut vm, &f, "Read", 0, 4)?, 4);
    assert_eq!(vm.read_native(ptr, 4)?, b"aXYd");
    assert_eq!(xfer(&mut vm, &f, "Write", 0, 1)?, 0);
    assert_eq!(error(&mut vm)?, IO);
    call(&mut vm, "Close", &[f])?;
    let f = open(&mut vm, path, WRITE | CREATE_ALWAYS)?;
    assert_eq!(
        call(&mut vm, "GetFileSize", &[f.clone()])?
            .unwrap()
            .as_i64()?,
        0
    );
    call(&mut vm, "Close", &[f])?;
    assert_eq!(error(&mut vm)?, 0);
    open(&mut vm, path, READ | CREATE_ALWAYS | OPEN_ALWAYS)?;
    assert_eq!(error(&mut vm)?, ARG);
    open(&mut vm, "C:/game/immutable.bin", WRITE | CREATE_ALWAYS)?;
    assert_eq!(error(&mut vm)?, DENIED);
    open(&mut vm, "C:/game/missing.bin", READ)?;
    assert_eq!(error(&mut vm)?, PATH);
    assert_eq!(fs::read(original)?, b"abcde");
    assert_eq!(fs::read(assets.join("immutable.bin"))?, b"keep");
    fs::remove_dir_all(root)?;
    Ok(())
}
